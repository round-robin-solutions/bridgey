//! `bridgey-accounts`: the service. `migrate`, `after-restore` and `--health` are for the operator and the container.

use bridgey_accounts::api::{self, App};
use bridgey_accounts::config::Config;
use bridgey_accounts::limits::PerAddress;
use bridgey_accounts::token::Verifier;
use bridgey_accounts::{store, upkeep};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

fn fail(message: &str) -> ! {
    eprintln!("{message}");
    std::process::exit(1)
}

/// Exit 0 when `/health/ready` answers 200.
fn health() -> ! {
    use std::io::{Read, Write};
    let port = std::env::var("BRIDGEY_ACCOUNTS_LISTEN").ok().and_then(|l| l.trim().parse::<SocketAddr>().ok()).map_or(8080, |a| a.port());
    let ok = std::net::TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], port)), Duration::from_secs(2))
        .and_then(|mut stream| {
            stream.set_read_timeout(Some(Duration::from_secs(8)))?;
            stream.write_all(b"GET /health/ready HTTP/1.0\r\nHost: localhost\r\n\r\n")?;
            let mut head = [0u8; 12];
            stream.read_exact(&mut head)?;
            Ok(head.ends_with(b" 200"))
        })
        .unwrap_or(false);
    std::process::exit(if ok { 0 } else { 1 })
}

#[tokio::main]
async fn main() {
    let command = std::env::args().nth(1).unwrap_or_else(|| "serve".into());
    if command == "--health" {
        health();
    }
    let config = Config::from_env(|name| std::env::var(name).ok()).unwrap_or_else(|e| fail(&e));
    // Before anything else: a token that can do too much must not sit in a running service. When the sign-in service
    // cannot be asked, boxes are still served, and the token is not used until it has been checked.
    let mut checked = false;
    if let Some(sign_in) = config.sign_in.as_ref().filter(|_| command != "migrate") {
        checked = upkeep::token_is_narrow(sign_in).await;
        if !checked && command == "after-restore" {
            fail("after-restore needs the sign-in service. Run it again before starting the service.");
        }
    }
    let pool = store::pool(&config.database_url, 16).unwrap_or_else(|e| fail(&e));
    let mut client = pool.get().await.unwrap_or_else(|_| fail("cannot reach the database"));
    match command.as_str() {
        "serve" | "migrate" => {
            if let Err(e) = store::migrate(&mut client).await {
                fail(&format!("migration failed: {}", e.code().map(|c| c.code()).unwrap_or("connection")));
            }
            if command == "migrate" {
                return;
            }
        }
        "after-restore" => {
            let Some(sign_in) = &config.sign_in else { fail("after-restore needs the sign-in service, to find accounts deleted since the backup") };
            match upkeep::after_restore(&mut client, sign_in).await {
                Ok(gone) => return println!("deleted again: {gone}"),
                Err(e) => fail(&format!("not finished: {e}. Run it again before starting the service.")),
            }
        }
        _ => fail("usage: bridgey-accounts [serve | migrate | after-restore | --health]"),
    }
    drop(client);

    let app = Arc::new(App {
        pool,
        verifier: Verifier::new(&config.issuer, &config.audience, &config.clients, &config.jwks_url),
        addresses: PerAddress::new(config.requests_per_minute),
        trust_proxy: config.trust_proxy,
        internal_token: config.internal_token.clone(),
    });
    let verifier = app.verifier.clone();
    tokio::spawn(async move {
        while !verifier.has_keys() {
            verifier.refresh().await;
            tokio::time::sleep(Duration::from_secs(31)).await;
        }
    });
    tokio::spawn(upkeep::run(app.clone(), config.sign_in.clone(), checked));

    let listen = |address: SocketAddr| async move { tokio::net::TcpListener::bind(address).await.unwrap_or_else(|e| fail(&format!("cannot listen on {address}: {}", e.kind()))) };
    if config.internal_token.is_some() {
        let internal = listen(config.internal_listen).await;
        let router = api::internal(app.clone());
        tokio::spawn(async move { axum::serve(internal, router).await });
    } else {
        eprintln!("no internal token: the sign-in service cannot delete boxes here");
    }
    let listener = listen(config.listen).await;
    eprintln!("bridgey-accounts {} listening on {}", env!("CARGO_PKG_VERSION"), config.listen);
    axum::serve(listener, api::public(app).into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(async {
            let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signal");
            tokio::select! { _ = term.recv() => {}, _ = tokio::signal::ctrl_c() => {} }
        })
        .await
        .unwrap_or_else(|e| fail(&format!("server: {}", e.kind())));
}
