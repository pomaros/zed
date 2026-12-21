// SPDX-License-Identifier: MIT
// Copyright (c) 2026 John Knipper

//! A language server that runs on another machine.
//!
//! Installed under a server's name (`rust-analyzer`, `taplo`, ...) in a
//! directory of PATH, this program connects to `lsp-host.py` at the address
//! in the `LSP_RELAY` variable (`host:port`), names the server, its arguments
//! and the current directory on one JSON line, then carries standard input to
//! the connection and the connection to standard output until both ends
//! close. The host starts the real server and translates paths between the
//! two machines; this side only moves bytes, so any protocol on stdio works.

use std::env;
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::path::Path;
use std::process::ExitCode;
use std::thread;

fn quote(text: &str) -> String {
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('"');
    for c in text.chars() {
        match c {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            c if (c as u32) < 0x20 => quoted.push_str(&format!("\\u{:04x}", c as u32)),
            c => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

fn header(server: &str, args: &[String], cwd: &str) -> String {
    let args: Vec<String> = args.iter().map(|arg| quote(arg)).collect();
    format!(
        "{{\"server\":{},\"args\":[{}],\"cwd\":{}}}\n",
        quote(server),
        args.join(","),
        quote(cwd)
    )
}

fn pump(mut from: impl Read, mut to: impl Write) -> io::Result<()> {
    let mut buffer = [0u8; 16 << 10];
    loop {
        let count = from.read(&mut buffer)?;
        if count == 0 {
            return Ok(());
        }
        to.write_all(&buffer[..count])?;
        to.flush()?;
    }
}

fn run() -> Result<(), String> {
    let mut argv = env::args();
    let program = argv.next().unwrap_or_default();
    let server = Path::new(&program)
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("no program name")?
        .to_string();
    let args: Vec<String> = argv.collect();
    let address = env::var("LSP_RELAY")
        .map_err(|_| format!("{server}: set LSP_RELAY to the host:port of lsp-host.py"))?;
    let cwd = env::current_dir()
        .map(|dir| dir.to_string_lossy().into_owned())
        .unwrap_or_default();

    let mut stream =
        TcpStream::connect(&address).map_err(|error| format!("{server}: {address}: {error}"))?;
    stream.set_nodelay(true).ok();
    stream
        .write_all(header(&server, &args, &cwd).as_bytes())
        .map_err(|error| format!("{server}: {error}"))?;

    let upstream = stream.try_clone().map_err(|error| format!("{server}: {error}"))?;
    let input = thread::spawn(move || {
        let result = pump(io::stdin().lock(), &upstream);
        // The server sees end of input when the client closes ours.
        upstream.shutdown(Shutdown::Write).ok();
        result
    });
    pump(&stream, io::stdout().lock()).map_err(|error| format!("{server}: {error}"))?;
    // The server is gone: whatever the client still writes has no reader.
    drop(input);
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}
