mod common;
use common::*;
use serde_json::json;
use std::{
    io::{Read, Write},
    net::TcpStream,
    time::Duration,
};
fn request(port: u16, token: &str, origin: &str, body: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    write!(stream,"POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nOrigin: {origin}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
    let mut result = String::new();
    stream.read_to_string(&mut result).unwrap();
    result
}
#[test]
fn streamable_http_requires_bearer_origin_and_uses_new_endpoint() {
    let fixture = Fixture::new();
    let (app, _state) = fixture.controller();
    let mut service = regis_app::service::HttpService::start(app.mcp_server()).unwrap();
    let port = service.address.port();
    let body=json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"app-test","version":"1"}}}).to_string();
    let origin = format!("http://127.0.0.1:{port}");
    assert!(request(port, "wrong", &origin, &body).starts_with("HTTP/1.1 401"));
    assert!(
        request(port, &service.token, "https://evil.invalid", &body).starts_with("HTTP/1.1 403")
    );
    let response = request(port, &service.token, &origin, &body);
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert!(response.to_lowercase().contains("mcp-session-id"));
    assert!(service.endpoint.ends_with("/mcp"));
    service.stop().unwrap();
}
#[test]
fn idle_http_shutdown_wakes_without_a_client_connection() {
    let fixture = Fixture::new();
    let (app, _) = fixture.controller();
    let mut service = regis_app::service::HttpService::start(app.mcp_server()).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert!(!service.is_finished());
    let started = std::time::Instant::now();
    service.stop().unwrap();
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(service.is_finished());
    service.stop().unwrap();
}

#[test]
fn admin_defaults_off_and_switches_cover_all_twelve_tools() {
    let fixture = Fixture::new();
    let mut options = fixture.options();
    options.privilege = regis_core::model::PrivilegeLevel::Admin;
    options.start_http = true;
    let (app, state) = regis_app::controller::AppController::new(&fixture.router, options).unwrap();
    assert!(!state.mcp_connected);
    assert!(!app.mcp_server().tools().boundary_state().unwrap().enabled);
    assert_eq!(state.mcp_tools.len(), 12);
}
