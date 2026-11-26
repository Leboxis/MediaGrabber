use std::path::PathBuf;
use std::process::Command;

const TEST_MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity version="1.0.0.0" processorArchitecture="*" name="MediaGrabber.Tests" type="win32"/>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
</assembly>
"#;

fn main() {
    tauri_build::build();
    embed_test_manifest();
}

fn embed_test_manifest() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let manifest = out_dir.join("media_grabber_test.manifest");
    let rc = out_dir.join("media_grabber_test.rc");
    let msvc = std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");

    let manifest_path = manifest.to_string_lossy().replace('\\', "\\\\");
    if std::fs::write(&manifest, TEST_MANIFEST).is_err()
        || std::fs::write(&rc, format!("1 24 \"{manifest_path}\"\n")).is_err()
    {
        println!("cargo:warning=impossible d'écrire le manifeste de test comctl32");
        return;
    }

    let resource = out_dir.join(if msvc {
        "media_grabber_test.res"
    } else {
        "media_grabber_test.o"
    });
    let compiler = if msvc { "rc.exe" } else { "windres.exe" };

    let mut command = Command::new(compiler);
    if msvc {
        command.arg(format!("/fo{}", resource.display())).arg(&rc);
    } else {
        command
            .arg(&rc)
            .arg("-O")
            .arg("coff")
            .arg("-o")
            .arg(&resource);
    }

    match command.status() {
        Ok(status) if status.success() => {
            println!("cargo:rustc-link-arg-tests={}", resource.display());
        }
        Ok(status) => {
            println!(
                "cargo:warning={compiler} a échoué ({status}) : manifeste de test non embarqué"
            );
        }
        Err(err) => {
            println!(
                "cargo:warning={compiler} introuvable ({err}) : manifeste de test non embarqué"
            );
        }
    }
}
