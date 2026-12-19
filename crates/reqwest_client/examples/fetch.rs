//! Fetch one URL with the HTTP client Zed starts with (same constructor, same
//! TLS configuration) and print the status, the size and the first bytes of
//! the body: the socket, timer, DNS and TLS path of the editor in a program
//! small enough to run from a shell.

use std::time::Instant;

use futures::AsyncReadExt as _;
use http_client::{AsyncBody, HttpClient as _};

fn main() {
    let url = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "https://example.com/".to_string());
    let started = Instant::now();
    // "plain" as second argument takes reqwest's own TLS setup instead of
    // Zed's, to tell a transport problem from a TLS configuration problem.
    let plain = std::env::args().nth(2).is_some_and(|mode| mode == "plain");
    let client = if plain {
        reqwest_client::ReqwestClient::user_agent("Zed-fetch-example")
    } else {
        reqwest_client::ReqwestClient::proxy_and_user_agent(None, "Zed-fetch-example")
    };
    let client = match client {
        Ok(client) => client,
        Err(error) => {
            println!("fetch: FAIL client: {error:#}");
            std::process::exit(20);
        }
    };
    println!("fetch: client ready after {:?}", started.elapsed());
    let result = futures::executor::block_on(async {
        let mut response = client.get(&url, AsyncBody::empty(), true).await?;
        println!(
            "fetch: status {} {:?} after {:?}",
            response.status(),
            response.version(),
            started.elapsed()
        );
        // Read in pieces and report the longest wait between two of them: a
        // stalled wakeup shows as one long gap, a slow link as many short ones.
        let mut body = Vec::new();
        let mut piece = vec![0u8; 64 * 1024];
        let mut last = Instant::now();
        let mut longest = (std::time::Duration::ZERO, 0usize);
        loop {
            let count = response.body_mut().read(&mut piece).await?;
            let gap = last.elapsed();
            if gap > longest.0 {
                longest = (gap, body.len());
            }
            last = Instant::now();
            if count == 0 {
                break;
            }
            body.extend_from_slice(&piece[..count]);
        }
        println!("fetch: longest wait {:?} at byte {}", longest.0, longest.1);
        anyhow::Ok((response.status(), body))
    });
    match result {
        Ok((status, body)) => {
            let head = String::from_utf8_lossy(&body[..body.len().min(120)]).replace('\n', " ");
            println!("fetch: {} bytes after {:?}: {head}", body.len(), started.elapsed());
            println!("fetch: {}", if status.is_success() { "PASS" } else { "FAIL status" });
            std::process::exit(if status.is_success() { 0 } else { 10 });
        }
        Err(error) => {
            println!("fetch: FAIL {error:#}");
            std::process::exit(20);
        }
    }
}
