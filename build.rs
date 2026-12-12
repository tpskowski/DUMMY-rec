use std::{env, fs, path::PathBuf, process::Command};

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    println!("cargo:rerun-if-changed=assets/dummy-rec.ico");
    println!("cargo:rerun-if-changed=assets/icon.rc");
    println!("cargo:rerun-if-env-changed=RC");
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let version = env!("CARGO_PKG_VERSION");
    // Include only the user-facing bullets for this version, never upgrade instructions.
    println!("cargo:rerun-if-changed=docs/releases");
    let notes = match fs::read_to_string(format!("docs/releases/v{version}.md")) {
        Ok(text) => text
            .lines()
            .take_while(|line| !line.starts_with("## "))
            .filter_map(|line| line.strip_prefix("- "))
            .map(|line| line.replace("**", "").replace('`', ""))
            .collect::<Vec<_>>()
            .join("\n"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => panic!("Cannot read release notes: {e}"),
    };
    println!("cargo:rerun-if-env-changed=DUMMY_REC_RELEASE_BUILD");
    if env::var_os("DUMMY_REC_RELEASE_BUILD").is_some() && notes.trim().is_empty() {
        panic!("Release v{version} requires highlights in docs/releases/v{version}.md");
    }
    fs::write(out_dir.join("whats-new.txt"), notes).unwrap();
    let numbers = [
        env!("CARGO_PKG_VERSION_MAJOR"),
        env!("CARGO_PKG_VERSION_MINOR"),
        env!("CARGO_PKG_VERSION_PATCH"),
        "0",
    ]
    .join(",");
    let resource = out_dir.join("dummy-rec.rc");
    let icon = env::current_dir().unwrap().join("assets/dummy-rec.ico");
    let template = fs::read_to_string("assets/icon.rc").unwrap();
    fs::write(
        &resource,
        template
            .replace("@ICON@", &icon.to_string_lossy().replace('\\', "/"))
            .replace("@VERSION@", version)
            .replace("@NUMBERS@", &numbers),
    )
    .unwrap();
    if env::var("TARGET").as_deref() == Ok("x86_64-pc-windows-gnu") {
        let output = out_dir.join("dummy-rec-icon.o");
        let status = Command::new("x86_64-w64-mingw32-windres")
            .arg("-i")
            .arg(&resource)
            .args(["-O", "coff", "-o"])
            .arg(&output)
            .status()
            .expect("Install the x86_64 MinGW-w64 resource compiler");
        assert!(status.success(), "MinGW icon compilation failed");
        println!("cargo:rustc-link-arg-bin=dummy-rec={}", output.display());
        return;
    }
    let output = out_dir.join("dummy-rec.res");
    // Cargo can run outside the developer shell, where rc.exe is absent from PATH.
    let compiler = env::var_os("RC")
        .map(PathBuf::from)
        .or_else(|| {
            let sdk = PathBuf::from(env::var_os("ProgramFiles(x86)")?).join("Windows Kits/10/bin");
            fs::read_dir(sdk)
                .ok()?
                .flatten()
                .map(|entry| entry.path().join("x64/rc.exe"))
                .filter(|path| path.is_file())
                .max()
        })
        .unwrap_or_else(|| "rc.exe".into());
    let status = Command::new(compiler)
        .args(["/nologo", "/fo"])
        .arg(&output)
        .arg(&resource)
        .status()
        .expect("Install the Windows SDK or set RC to the path of rc.exe");
    assert!(status.success(), "Windows icon compilation failed");
    println!("cargo:rustc-link-arg-bin=dummy-rec={}", output.display());
}
