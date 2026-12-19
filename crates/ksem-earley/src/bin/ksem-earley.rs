//! 표준 입력의 문법·격자를 읽어 공유 포리스트를 표준 출력에 스트리밍으로 씁니다(`text` 모듈 형식).
use std::io::{BufReader, BufWriter, Write};

fn exit_usage(msg: &str) -> ! {
    let _ = writeln!(std::io::stderr(), "{msg}");
    std::process::exit(2);
}

fn main() {
    // 인자를 표준 입력보다 먼저 검증한다. 비UTF-8 인자·오타 플래그는 사용법
    // 오류(종료 코드 2)이고, argv[0] 은 검사 대상이 아니다 (#904).
    let mut cert = false;
    let mut want_help = false;
    for a in std::env::args_os().skip(1) {
        let Ok(a) = a.into_string() else {
            exit_usage("사용: ksem-earley [--cert] (인자가 UTF-8 이 아닙니다)");
        };
        match a.as_str() {
            "--cert" if !cert => cert = true,
            "--help" | "-h" => want_help = true,
            other => {
                exit_usage(&format!("사용: ksem-earley [--cert] (알 수 없는 인자: {other})"));
            }
        }
    }
    if want_help {
        if writeln!(std::io::stdout(), "사용: ksem-earley [--cert]").is_err() {
            std::process::exit(2);
        }
        return;
    }
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let reader = BufReader::new(stdin.lock());
    let mut writer = BufWriter::new(stdout.lock());
    if let Err(e) = ksem_earley::text::run_streaming(reader, &mut writer, ksem_earley::Limits::default(), cert) {
        exit_usage(&e);
    }
    if let Err(e) = writer.flush() {
        exit_usage(&format!("출력 플러시 오류: {e}"));
    }
}
