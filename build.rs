fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=language-release.txt");
    language_release();
    // Keep the Windows CLI's native stack reserve in line with the Unix
    // hosts used for the language's bounded recursive compilation passes.
    // PE reserves address space here, not eight MiB of committed memory.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    match std::env::var("CARGO_CFG_TARGET_ENV").as_deref() {
        Ok("msvc") => println!("cargo:rustc-link-arg-bin=flux=/STACK:8388608"),
        Ok("gnu") => println!("cargo:rustc-link-arg-bin=flux=-Wl,--stack,8388608"),
        _ => {}
    }
}

fn language_release() {
    let mut lines = include_str!("language-release.txt").lines();
    let (draft, name) = lines
        .next()
        .and_then(|line| line.split_once(' '))
        .expect("language-release.txt must contain a draft and release name");
    let valid_draft = draft.split_once('.').is_some_and(|(major, minor)| {
        [major, minor]
            .into_iter()
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
    });
    assert!(
        valid_draft
            && !name.is_empty()
            && name.trim() == name
            && !name.chars().any(char::is_control)
            && lines.next().is_none(),
        "language-release.txt must be one line: MAJOR.MINOR RELEASE NAME"
    );
    println!("cargo:rustc-env=FLUX_LANGUAGE_DRAFT={draft}");
    println!("cargo:rustc-env=FLUX_LANGUAGE_RELEASE={name}");
}
