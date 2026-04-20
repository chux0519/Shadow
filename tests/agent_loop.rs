use std::{
    fs,
    io::{Read, Write},
    net::TcpListener,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
};

use shadow_agent::{
    agent::Agent,
    config::{CommandsPolicy, Config, FilesPolicy},
};

#[test]
fn agent_runs_openai_tool_loop_against_mock_server() {
    let workspace = std::env::temp_dir().join(format!(
        "shadow-agent-loop-{}-{}",
        std::process::id(),
        now_nanos()
    ));
    fs::create_dir_all(&workspace).unwrap();
    fs::write(workspace.join("note.txt"), "hello from file\n").unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let server_hits = Arc::clone(&hits);
    let handle = thread::spawn(move || {
        for stream in listener.incoming().take(2) {
            let mut stream = stream.unwrap();
            read_http_request(&mut stream);
            let hit = server_hits.fetch_add(1, Ordering::SeqCst);
            let body = if hit == 0 {
                r#"{"choices":[{"message":{"role":"assistant","content":null,"tool_calls":[{"id":"call_1","type":"function","function":{"name":"read_file","arguments":"{\"file_path\":\"note.txt\"}"}}]}}]}"#
            } else {
                r#"{"choices":[{"message":{"role":"assistant","content":"read ok"}}]}"#
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).unwrap();
        }
    });

    let cfg = Config {
        task: "read note".into(),
        base_url: format!("http://{addr}/v1"),
        api_key: String::new(),
        model: "mock".into(),
        http_proxy: None,
        no_proxy: Vec::new(),
        workdir: workspace.clone(),
        max_iters: 3,
        session_id: shadow_agent::db::new_session_id(),
        resume_session_id: None,
        trajectory: None,
        report: None,
        context_chars: 100_000,
        files_policy: FilesPolicy::Some,
        commands_policy: CommandsPolicy::All,
        read_guard: true,
        quiet: true,
    };
    let mut agent = Agent::new(cfg).unwrap();
    let answer = agent.run().unwrap();

    assert_eq!(answer, "read ok");
    assert_eq!(hits.load(Ordering::SeqCst), 2);
    handle.join().unwrap();
    fs::remove_dir_all(workspace).ok();
}

fn read_http_request(stream: &mut impl Read) {
    let mut buf = Vec::new();
    let mut chunk = [0_u8; 4096];
    loop {
        let n = stream.read(&mut chunk).unwrap();
        if n == 0 {
            return;
        }
        buf.extend_from_slice(&chunk[..n]);
        let Some(header_end) = find_header_end(&buf) else {
            continue;
        };
        let headers = String::from_utf8_lossy(&buf[..header_end]);
        let content_length = headers
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                if name.eq_ignore_ascii_case("content-length") {
                    value.trim().parse::<usize>().ok()
                } else {
                    None
                }
            })
            .unwrap_or(0);
        let body_start = header_end + 4;
        if buf.len().saturating_sub(body_start) >= content_length {
            return;
        }
    }
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn now_nanos() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
}
