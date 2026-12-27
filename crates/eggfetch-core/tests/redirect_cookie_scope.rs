//! Wire-level cookie scope invariants across redirects.

#![cfg(all(
    feature = "cookies",
    feature = "redirects",
    feature = "transport-http1"
))]

use eggfetch_core::{cookie::CookieJar, Client, Timeout};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

async fn serve(listener: TcpListener, replies: Vec<String>) -> Vec<String> {
    let mut cookies = Vec::new();
    for reply in replies {
        let (stream, _) = listener.accept().await.unwrap();
        let mut reader = BufReader::new(stream);
        let mut cookie = String::new();
        loop {
            let mut line = String::new();
            assert!(reader.read_line(&mut line).await.unwrap() > 0);
            if line == "\r\n" {
                break;
            }
            if let Some((name, value)) = line.split_once(':') {
                if name.eq_ignore_ascii_case("cookie") {
                    cookie = value.trim().to_owned();
                }
            }
        }
        cookies.push(cookie);
        reader.get_mut().write_all(reply.as_bytes()).await.unwrap();
        reader.get_mut().shutdown().await.unwrap();
    }
    cookies
}

fn redirect(location: &str) -> String {
    format!("HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
}

fn ok() -> String {
    "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned()
}

fn client(jar: CookieJar) -> Client {
    Client::builder()
        .cookie_jar(jar)
        .follow_redirects(true)
        .timeout(Timeout::from_secs(5))
        .build()
}

fn default_jar() -> CookieJar {
    let jar = CookieJar::new();
    jar.set_default_cookie("local_default".into(), "fixture".into())
        .unwrap();
    jar
}

#[tokio::test]
async fn same_origin_default_cookie_remains_available() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/start", listener.local_addr().unwrap());
    let task = tokio::spawn(serve(listener, vec![redirect("/next"), ok()]));
    let response = client(default_jar())
        .get(&url)
        .unwrap()
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 200);
    assert_eq!(response.history().len(), 1);
    assert_eq!(
        task.await.unwrap(),
        ["local_default=fixture", "local_default=fixture"]
    );
}

#[tokio::test]
async fn cross_origin_redirects_exclude_defaults_but_preserve_scoped_cookies() {
    let first = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let second = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let first_url = format!("http://{}/start", first.local_addr().unwrap());
    let round_trip = format!("http://{}/end", first.local_addr().unwrap());
    let second_url = format!(
        "http://localhost:{}/step",
        second.local_addr().unwrap().port()
    );

    let jar = default_jar();
    jar.set_default_cookie("second_scoped".into(), "unscoped".into())
        .unwrap();
    jar.update_from_response(
        &url::Url::parse(&first_url).unwrap(),
        &[
            "first_scoped=one; Path=/".to_owned(),
            "first_secure=hidden; Path=/; Secure".to_owned(),
        ],
    );
    jar.update_from_response(
        &url::Url::parse(&second_url).unwrap(),
        &[
            "second_scoped=two; Path=/".to_owned(),
            "wrong_path=hidden; Path=/unrelated".to_owned(),
        ],
    );

    let first_task = tokio::spawn(serve(first, vec![redirect(&second_url), ok()]));
    let second_task = tokio::spawn(serve(
        second,
        vec![redirect("/next"), redirect(&round_trip)],
    ));
    let client = client(jar);
    let response = client.get(&first_url).unwrap().send().await.unwrap();
    assert_eq!(response.status().as_u16(), 200);
    assert_eq!(response.history().len(), 3);
    let first_seen = first_task.await.unwrap();
    let second_seen = second_task.await.unwrap();

    assert!(first_seen[0].contains("local_default=fixture"));
    assert!(first_seen[0].contains("first_scoped=one"));
    assert!(!first_seen[0].contains("first_secure"));
    assert_eq!(second_seen, ["second_scoped=two", "second_scoped=two"]);
    assert_eq!(first_seen[1], "first_scoped=one");
}

#[tokio::test]
async fn explicit_cookie_is_stripped_and_scoped_jar_is_used_on_redirect() {
    let source = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let destination = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let source_url = format!("http://{}/start", source.local_addr().unwrap());
    let destination_url = format!("http://{}/end", destination.local_addr().unwrap());
    let jar = default_jar();
    jar.update_from_response(
        &url::Url::parse(&destination_url).unwrap(),
        &["scoped=fixture; Path=/".to_owned()],
    );

    let source_task = tokio::spawn(serve(source, vec![redirect(&destination_url)]));
    let destination_task = tokio::spawn(serve(destination, vec![ok()]));
    let response = client(jar)
        .get(&source_url)
        .unwrap()
        .header("cookie", "request_cookie=fixture")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 200);
    assert_eq!(source_task.await.unwrap(), ["request_cookie=fixture"]);
    assert_eq!(destination_task.await.unwrap(), ["scoped=fixture"]);
}
