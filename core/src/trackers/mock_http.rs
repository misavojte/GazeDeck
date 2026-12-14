//! `mock_http`: a fixed-route HTTP stand-in for a tracker's control API (test only).

use std::sync::Arc;

/// Stand-in for a tracker's HTTP control API: answers fixed `(path, body)` pairs with 200, else 404, one connection per request. Shared by both trackers' client and probe tests.
pub(crate) async fn mock_http(routes: Vec<(String, String)>) -> u16 {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let routes = Arc::new(routes);
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let routes = routes.clone();
            tokio::spawn(async move {
                let mut req = Vec::new();
                let mut byte = [0u8; 1];
                while !req.ends_with(b"\r\n\r\n") && sock.read_exact(&mut byte).await.is_ok() {
                    req.push(byte[0]);
                }
                let head = String::from_utf8_lossy(&req);
                let path = head.split_whitespace().nth(1).unwrap_or_default();
                let (status, body) = routes
                    .iter()
                    .find(|(p, _)| p == path)
                    .map_or(("404 Not Found", ""), |(_, b)| ("200 OK", b.as_str()));
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.shutdown().await;
            });
        }
    });
    port
}
