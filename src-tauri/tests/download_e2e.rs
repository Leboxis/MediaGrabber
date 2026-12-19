use std::collections::HashSet;
use std::fs;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use tempfile::tempdir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use media_grabber_lib::chunk_engine::{part_path, plan_chunks, ChunkEngine, RefreshFn};
use media_grabber_lib::config::AppConfig;
use media_grabber_lib::error::AppError;
use media_grabber_lib::hashing::{sha256_bytes, sha256_file};
use media_grabber_lib::http_client::HttpSession;
use media_grabber_lib::logging::LogManager;
use media_grabber_lib::models::{MediaItem, MediaType};
use media_grabber_lib::state::StateDB;

const MIB: u64 = 1024 * 1024;

#[derive(Clone, Debug)]
struct RecordedRequest {
    method: String,
    path: String,
    range: Option<(u64, u64)>,
}

struct ServerResponse {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl ServerResponse {
    fn ok(body: Vec<u8>) -> Self {
        let len = body.len();
        Self {
            status: 200,
            headers: vec![
                ("Content-Length".to_string(), len.to_string()),
                ("Connection".to_string(), "close".to_string()),
            ],
            body,
        }
    }

    fn partial(start: u64, end: u64, total: u64, body: Vec<u8>) -> Self {
        let len = body.len();
        Self {
            status: 206,
            headers: vec![
                (
                    "Content-Range".to_string(),
                    format!("bytes {start}-{end}/{total}"),
                ),
                ("Content-Length".to_string(), len.to_string()),
                ("Accept-Ranges".to_string(), "bytes".to_string()),
                ("Connection".to_string(), "close".to_string()),
            ],
            body,
        }
    }

    fn forbidden() -> Self {
        Self::empty(403)
    }

    fn server_error() -> Self {
        Self::empty(500)
    }

    fn empty(status: u16) -> Self {
        Self {
            status,
            headers: vec![
                ("Content-Length".to_string(), "0".to_string()),
                ("Connection".to_string(), "close".to_string()),
            ],
            body: Vec::new(),
        }
    }
}

type Handler = Arc<dyn Fn(&RecordedRequest) -> ServerResponse + Send + Sync>;

struct TestServer {
    addr: SocketAddr,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    task: JoinHandle<()>,
}

impl TestServer {
    async fn start(handler: Handler) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind loopback");
        let addr = listener.local_addr().expect("adresse locale");
        let requests = Arc::new(Mutex::new(Vec::new()));

        let task = tokio::spawn({
            let requests = Arc::clone(&requests);
            let handler = Arc::clone(&handler);
            async move {
                loop {
                    let Ok((mut socket, _)) = listener.accept().await else {
                        break;
                    };
                    let requests = Arc::clone(&requests);
                    let handler = Arc::clone(&handler);
                    tokio::spawn(async move {
                        if let Some(request) = read_request(&mut socket).await {
                            requests
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner())
                                .push(request.clone());
                            let response = handler(&request);
                            let _ = write_response(&mut socket, response).await;
                        }
                    });
                }
            }
        });

        Self {
            addr,
            requests,
            task,
        }
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.addr)
    }

    fn take_requests(&self) -> Vec<RecordedRequest> {
        std::mem::take(
            &mut *self
                .requests
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        )
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn read_request(socket: &mut TcpStream) -> Option<RecordedRequest> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        let n = socket.read(&mut chunk).await.ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.windows(4).any(|window| window == b"\r\n\r\n") || buf.len() > 16 * 1024 {
            break;
        }
    }
    if buf.is_empty() {
        return None;
    }

    let text = String::from_utf8_lossy(&buf);
    let mut lines = text.split("\r\n");
    let request_line = lines.next()?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();
    let path = target.split('?').next().unwrap_or(&target).to_string();

    let mut range = None;
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("range") {
                range = parse_range(value.trim());
            }
        }
    }

    Some(RecordedRequest {
        method,
        path,
        range,
    })
}

fn parse_range(value: &str) -> Option<(u64, u64)> {
    let spec = value.strip_prefix("bytes=")?;
    let (start, end) = spec.split_once('-')?;
    let start = start.trim().parse().ok()?;
    let end = if end.trim().is_empty() {
        u64::MAX
    } else {
        end.trim().parse().ok()?
    };
    Some((start, end))
}

async fn write_response(socket: &mut TcpStream, response: ServerResponse) -> std::io::Result<()> {
    let reason = match response.status {
        200 => "OK",
        206 => "Partial Content",
        403 => "Forbidden",
        500 => "Internal Server Error",
        _ => "Error",
    };
    let mut head = format!("HTTP/1.1 {} {reason}\r\n", response.status);
    for (name, value) in &response.headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");

    socket.write_all(head.as_bytes()).await?;
    socket.write_all(&response.body).await?;
    socket.shutdown().await
}

fn ranged_handler(
    payload: Arc<Vec<u8>>,
    fail_starts: HashSet<u64>,
    forbidden_path: Option<String>,
) -> Handler {
    Arc::new(move |request| {
        if forbidden_path.as_deref() == Some(request.path.as_str()) {
            return ServerResponse::forbidden();
        }

        let total = payload.len() as u64;
        match request.range {
            Some((start, end)) if end > start => {
                if fail_starts.contains(&start) {
                    return ServerResponse::server_error();
                }
                let end = end.min(total - 1);
                let start = start.min(end);
                let body = payload[start as usize..=end as usize].to_vec();
                ServerResponse::partial(start, end, total, body)
            }
            Some((start, _)) => {
                let start = start.min(total - 1);
                ServerResponse::partial(start, start, total, vec![payload[start as usize]])
            }
            None => ServerResponse::ok(payload.to_vec()),
        }
    })
}

fn no_range_handler(payload: Arc<Vec<u8>>) -> Handler {
    Arc::new(move |_request| ServerResponse::ok(payload.to_vec()))
}

fn make_engine(
    cfg: &AppConfig,
    session: Arc<HttpSession>,
    state: Arc<StateDB>,
    base_dir: PathBuf,
    hash_dedupe: bool,
) -> ChunkEngine {
    ChunkEngine {
        cfg: cfg.download.clone(),
        session,
        state,
        base_dir,
        fallback_dir: None,
        hash_dedupe,
        on_progress: Arc::new(|_: &str, _: i64| {}),
        on_chunk: Arc::new(|_: &str, _: usize, _: usize| {}),
        on_meta: Arc::new(|_: &MediaItem| {}),
    }
}

fn media_item(media_id: &str, filename: &str, url: String) -> MediaItem {
    let mut item = MediaItem::new("xfetish", media_id, MediaType::Video, url.clone());
    item.url = Some(url);
    item.referer = "http://127.0.0.1/".to_string();
    item.title = filename.to_string();
    item.filename = filename.to_string();
    item
}

fn payload_of(len: usize) -> Vec<u8> {
    (0..len).map(|index| (index % 251) as u8).collect()
}

fn test_config() -> AppConfig {
    let mut cfg = AppConfig::default();
    cfg.download.min_size_mb_for_chunks = 0.1;
    cfg.download.chunk_size_mb = 1.0;
    cfg.download.retries = 1;
    cfg.download.backoff_base_s = 0.01;
    cfg
}

#[tokio::test]
async fn resume_ne_retelecharge_que_les_manquants() {
    const TOTAL: usize = 5 * 1024 * 1024;
    let payload = Arc::new(payload_of(TOTAL));
    let broken = TestServer::start(ranged_handler(
        Arc::clone(&payload),
        HashSet::from([MIB, 3 * MIB]),
        None,
    ))
    .await;
    let healthy =
        TestServer::start(ranged_handler(Arc::clone(&payload), HashSet::new(), None)).await;

    let tmp = tempdir().unwrap();
    let base = tmp.path().to_path_buf();
    let state = Arc::new(StateDB::open(&tmp.path().join(".grabber").join("state.db")).unwrap());
    let cfg = test_config();
    let session = Arc::new(HttpSession::new(cfg.clone(), true).unwrap());
    let logs = LogManager::noop();
    let logger = logs.task_logger("resume");
    let cancel = CancellationToken::new();

    let mut first = media_item("resume-1", "a.mp4", broken.url("/a.mp4"));
    let engine = make_engine(
        &cfg,
        Arc::clone(&session),
        Arc::clone(&state),
        base.clone(),
        true,
    );
    let first_result = engine
        .download(&mut first, None, None, cancel.clone(), &logger)
        .await;
    assert!(
        first_result.is_err(),
        "le premier run doit échouer sur les morceaux 1 et 3"
    );

    let dest = base.join(first.rel_path());
    let part = part_path(&dest, ".part");
    assert!(part.exists(), "le .part doit rester pour la reprise");
    assert!(
        !dest.exists(),
        "le fichier final ne doit pas exister après l'échec"
    );
    assert_eq!(part.metadata().unwrap().len(), TOTAL as u64);

    let plan = plan_chunks(TOTAL as u64, MIB).unwrap();
    let recorded = state.done_chunks("xfetish", "resume-1").unwrap();
    assert!(
        !recorded.is_empty(),
        "des morceaux valides doivent être enregistrés"
    );
    let recorded_starts: HashSet<u64> = recorded
        .iter()
        .map(|(index, _, _)| plan[*index].start)
        .collect();
    assert_eq!(
        recorded_starts.len(),
        plan.len() - 2,
        "les morceaux sains ne doivent pas être annulés par une erreur isolée"
    );

    let _ = broken.take_requests();

    let mut second = media_item("resume-1", "a.mp4", healthy.url("/a.mp4"));
    let engine = make_engine(
        &cfg,
        Arc::clone(&session),
        Arc::clone(&state),
        base.clone(),
        true,
    );
    let final_dest = engine
        .download(&mut second, None, None, CancellationToken::new(), &logger)
        .await
        .expect("la reprise doit aboutir");
    assert!(final_dest.exists());
    assert_eq!(final_dest.metadata().unwrap().len(), TOTAL as u64);
    assert_eq!(
        sha256_file(&final_dest).unwrap(),
        sha256_bytes(payload.as_slice()),
        "le fichier repris doit être identique à l'original"
    );

    let requests = healthy.take_requests();
    let requested_starts: HashSet<u64> = requests
        .iter()
        .filter_map(|request| match request.range {
            Some((start, end)) if end > start => Some(start),
            _ => None,
        })
        .collect();
    let missing_starts: HashSet<u64> = plan
        .iter()
        .filter(|chunk| !recorded_starts.contains(&chunk.start))
        .map(|chunk| chunk.start)
        .collect();
    assert!(recorded_starts.len() < plan.len());
    assert!(
        missing_starts.contains(&MIB),
        "le morceau commençant à 1 MiB doit manquer"
    );
    assert!(
        missing_starts.contains(&(3 * MIB)),
        "le morceau commençant à 3 MiB doit manquer"
    );

    assert!(
        recorded_starts.is_disjoint(&requested_starts),
        "un morceau déjà enregistré a été redemandé : {requested_starts:?}"
    );
    assert_eq!(
        requested_starts, missing_starts,
        "seuls les morceaux manquants doivent être redemandés"
    );
}

#[tokio::test]
async fn doublon_contenu_detecte_par_sha256() {
    const TOTAL: usize = 256 * 1024;
    let payload = Arc::new(payload_of(TOTAL));
    let server =
        TestServer::start(ranged_handler(Arc::clone(&payload), HashSet::new(), None)).await;

    let tmp = tempdir().unwrap();
    let base = tmp.path().to_path_buf();
    let state = Arc::new(StateDB::open(&tmp.path().join("state.db")).unwrap());
    let cfg = test_config();
    let session = Arc::new(HttpSession::new(cfg.clone(), true).unwrap());
    let logs = LogManager::noop();
    let logger = logs.task_logger("dupe");
    let expected = sha256_bytes(payload.as_slice());

    let mut first = media_item("dupe-1", "d1.mp4", server.url("/same.mp4"));
    let engine = make_engine(
        &cfg,
        Arc::clone(&session),
        Arc::clone(&state),
        base.clone(),
        true,
    );
    let first_dest = engine
        .download(&mut first, None, None, CancellationToken::new(), &logger)
        .await
        .expect("premier téléchargement");
    assert_eq!(sha256_file(&first_dest).unwrap(), expected);
    let first_rel_path = first.rel_path();
    assert_eq!(
        state.has_hash(&expected).unwrap().as_deref(),
        Some(first_rel_path.as_str())
    );

    let mut second = media_item("dupe-2", "d2.mp4", server.url("/same.mp4"));
    let engine = make_engine(
        &cfg,
        Arc::clone(&session),
        Arc::clone(&state),
        base.clone(),
        true,
    );
    let err = engine
        .download(&mut second, None, None, CancellationToken::new(), &logger)
        .await
        .expect_err("le second contenu identique doit être refusé");

    match err {
        AppError::DuplicateContent(known) => assert_eq!(
            known, first_rel_path,
            "le doublon doit pointer vers le premier fichier"
        ),
        other => panic!("erreur inattendue : {other:?}"),
    }
    assert_eq!(
        state.has_hash(&expected).unwrap().as_deref(),
        Some(first_rel_path.as_str())
    );
}

#[tokio::test]
async fn token_403_declenche_refresh_callback() {
    const TOTAL: usize = 5 * 1024 * 1024;
    let payload = Arc::new(payload_of(TOTAL));
    let server = TestServer::start(ranged_handler(
        Arc::clone(&payload),
        HashSet::new(),
        Some("/expired.mp4".to_string()),
    ))
    .await;

    let tmp = tempdir().unwrap();
    let base = tmp.path().to_path_buf();
    let state = Arc::new(StateDB::open(&tmp.path().join("state.db")).unwrap());
    let cfg = test_config();
    let session = Arc::new(HttpSession::new(cfg.clone(), true).unwrap());
    let logs = LogManager::noop();
    let logger = logs.task_logger("refresh");

    let fresh_url = server.url("/fresh.mp4");
    let refresh_cb: RefreshFn = {
        let fresh_url = fresh_url.clone();
        Arc::new(move |item: &mut MediaItem| {
            let url = fresh_url.clone();
            Box::pin(async move {
                item.url = Some(url.clone());
                Ok(url)
            })
        })
    };

    let mut item = media_item("refresh-1", "r.mp4", server.url("/expired.mp4"));
    let engine = make_engine(
        &cfg,
        Arc::clone(&session),
        Arc::clone(&state),
        base.clone(),
        true,
    );
    let dest = engine
        .download(
            &mut item,
            Some(refresh_cb),
            None,
            CancellationToken::new(),
            &logger,
        )
        .await
        .expect("le rafraîchissement du token doit aboutir");

    assert!(dest.exists());
    assert_eq!(
        sha256_file(&dest).unwrap(),
        sha256_bytes(payload.as_slice())
    );
    assert_eq!(
        item.url.as_deref(),
        Some(fresh_url.as_str()),
        "l'URL rafraîchie doit remplacer l'URL expirée"
    );

    let requests = server.take_requests();
    assert!(
        requests
            .iter()
            .any(|request| request.path == "/expired.mp4"),
        "le serveur doit avoir reçu la requête expirée"
    );
    let fresh_requests = requests
        .iter()
        .filter(|request| request.path == "/fresh.mp4")
        .count();
    assert!(
        fresh_requests > 1,
        "la sonde et les morceaux doivent passer par /fresh.mp4"
    );
}

#[tokio::test]
async fn repli_flux_unique_sans_range() {
    const TOTAL: usize = 2 * 1024 * 1024;
    let payload = Arc::new(payload_of(TOTAL));
    let server = TestServer::start(no_range_handler(Arc::clone(&payload))).await;

    let tmp = tempdir().unwrap();
    let base = tmp.path().to_path_buf();
    let state = Arc::new(StateDB::open(&tmp.path().join("state.db")).unwrap());
    let cfg = test_config();
    let session = Arc::new(HttpSession::new(cfg.clone(), true).unwrap());
    let logs = LogManager::noop();
    let logger = logs.task_logger("single");

    let mut item = media_item("single-1", "s.mp4", server.url("/s.mp4"));
    let engine = make_engine(
        &cfg,
        Arc::clone(&session),
        Arc::clone(&state),
        base.clone(),
        true,
    );
    let dest = engine
        .download(&mut item, None, None, CancellationToken::new(), &logger)
        .await
        .expect("le repli en flux unique doit aboutir");

    assert!(dest.exists());
    assert_eq!(dest.metadata().unwrap().len(), TOTAL as u64);
    assert_eq!(
        sha256_file(&dest).unwrap(),
        sha256_bytes(payload.as_slice())
    );

    let requests = server.take_requests();
    assert_eq!(
        requests.len(),
        2,
        "sonde puis GET complet attendus : {requests:?}"
    );
    assert_eq!(requests[0].range, Some((0, 0)));
    assert_eq!(requests[1].range, None);
    assert!(requests.iter().all(|request| request.method == "GET"));
}

#[tokio::test]
async fn flux_unique_reprend_le_part_existant() {
    const TOTAL: usize = 1024 * 1024;
    const RESUME: usize = TOTAL / 2;

    let payload = Arc::new(payload_of(TOTAL));
    let handler_payload = Arc::clone(&payload);
    let server = TestServer::start(Arc::new(move |request| {
        let total = handler_payload.len() as u64;
        match request.range {
            Some((0, 0)) => ServerResponse::partial(0, 0, total, vec![handler_payload[0]]),
            Some((start, _)) => {
                let end = total - 1;
                ServerResponse::partial(
                    start,
                    end,
                    total,
                    handler_payload[start as usize..=end as usize].to_vec(),
                )
            }
            None => ServerResponse::ok(handler_payload.to_vec()),
        }
    }))
    .await;

    let tmp = tempdir().unwrap();
    let base = tmp.path().to_path_buf();
    let state = Arc::new(StateDB::open(&tmp.path().join("state.db")).unwrap());
    let cfg = test_config();
    let session = Arc::new(HttpSession::new(cfg.clone(), true).unwrap());
    let logs = LogManager::noop();
    let logger = logs.task_logger("single-resume");
    let mut item = media_item("single-resume", "resume.mp4", server.url("/resume.mp4"));
    let dest = base.join(item.rel_path());
    fs::create_dir_all(dest.parent().unwrap()).unwrap();
    let part = part_path(&dest, ".part");
    fs::write(&part, &payload[..RESUME]).unwrap();

    let progress = Arc::new(Mutex::new(Vec::new()));
    let mut engine = make_engine(
        &cfg,
        Arc::clone(&session),
        Arc::clone(&state),
        base.clone(),
        true,
    );
    let progress_sink = Arc::clone(&progress);
    engine.on_progress = Arc::new(move |_, delta| {
        progress_sink.lock().unwrap().push(delta);
    });

    let final_dest = engine
        .download(&mut item, None, None, CancellationToken::new(), &logger)
        .await
        .expect("le flux unique doit reprendre le .part existant");

    assert_eq!(
        sha256_file(&final_dest).unwrap(),
        sha256_bytes(payload.as_slice())
    );
    assert_eq!(item.meta_u64("resumed_bytes"), Some(RESUME as u64));

    let requests = server.take_requests();
    assert_eq!(
        requests.len(),
        2,
        "sonde puis Range de reprise : {requests:?}"
    );
    assert_eq!(requests[0].range, Some((0, 0)));
    assert_eq!(requests[1].range, Some((RESUME as u64, u64::MAX)));

    let deltas = progress.lock().unwrap();
    assert!(deltas.iter().all(|delta| *delta >= 0));
    assert_eq!(
        deltas.iter().copied().sum::<i64>(),
        (TOTAL - RESUME) as i64,
        "seuls les octets nouvellement reçus doivent être comptés"
    );
}

#[tokio::test]
async fn flux_unique_reprend_apres_une_connexion_interrompue() {
    const TOTAL: usize = 1024 * 1024;
    const RESUME: usize = TOTAL / 2;

    let payload = Arc::new(payload_of(TOTAL));
    let handler_payload = Arc::clone(&payload);
    let server = TestServer::start(Arc::new(move |request| {
        let total = handler_payload.len() as u64;
        match request.range {
            Some((0, 0)) => ServerResponse::partial(0, 0, total, vec![handler_payload[0]]),
            Some((start, _)) => {
                let end = total - 1;
                ServerResponse::partial(
                    start,
                    end,
                    total,
                    handler_payload[start as usize..=end as usize].to_vec(),
                )
            }
            None => ServerResponse {
                status: 200,
                headers: vec![
                    ("Content-Length".to_string(), total.to_string()),
                    ("Connection".to_string(), "close".to_string()),
                ],
                body: handler_payload[..RESUME].to_vec(),
            },
        }
    }))
    .await;

    let tmp = tempdir().unwrap();
    let base = tmp.path().to_path_buf();
    let state = Arc::new(StateDB::open(&tmp.path().join("state.db")).unwrap());
    let cfg = test_config();
    let session = Arc::new(HttpSession::new(cfg.clone(), true).unwrap());
    let logs = LogManager::noop();
    let logger = logs.task_logger("single-retry");
    let mut item = media_item("single-retry", "retry.mp4", server.url("/retry.mp4"));
    let progress = Arc::new(Mutex::new(Vec::new()));
    let mut engine = make_engine(
        &cfg,
        Arc::clone(&session),
        Arc::clone(&state),
        base.clone(),
        true,
    );
    let progress_sink = Arc::clone(&progress);
    engine.on_progress = Arc::new(move |_, delta| {
        progress_sink.lock().unwrap().push(delta);
    });

    let final_dest = engine
        .download(&mut item, None, None, CancellationToken::new(), &logger)
        .await
        .expect("la seconde tentative doit reprendre les octets conservés");

    assert_eq!(
        sha256_file(&final_dest).unwrap(),
        sha256_bytes(payload.as_slice())
    );

    let requests = server.take_requests();
    assert_eq!(
        requests.len(),
        3,
        "sonde, flux coupé puis Range : {requests:?}"
    );
    assert_eq!(requests[1].range, None);
    assert_eq!(requests[2].range, Some((RESUME as u64, u64::MAX)));

    let deltas = progress.lock().unwrap();
    assert!(deltas.iter().all(|delta| *delta >= 0));
    assert_eq!(deltas.iter().copied().sum::<i64>(), TOTAL as i64);
}
