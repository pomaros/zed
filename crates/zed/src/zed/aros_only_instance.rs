// SPDX-License-Identifier: MIT
// Copyright (c) 2026 John Knipper

//! One Zed per release channel on AROS: a public message port named after
//! the channel (c/single_instance.c). The first Zed listens on it; a later
//! one hands it its paths and URLs and exits.

use std::ffi::{CString, c_char, c_int, c_long, c_ulong};
use std::thread;

use release_channel::RELEASE_CHANNEL_NAME;

use super::{OpenListener, RawOpenRequest};

unsafe extern "C" {
    fn zed_aros_instance_claim(name: *const c_char) -> c_int;
    fn zed_aros_instance_forward(name: *const c_char, data: *const c_char, length: c_ulong)
    -> c_int;
    fn zed_aros_instance_listen() -> c_int;
    fn zed_aros_instance_next(buffer: *mut c_char, capacity: c_ulong) -> c_long;
}

const REQUEST_CAPACITY: usize = 64 << 10;

fn port_name() -> CString {
    CString::new(format!("ZED.{}", *RELEASE_CHANNEL_NAME)).expect("channel name without NUL")
}

/// Requests travel as NUL-separated URLs.
fn encode(urls: &[String]) -> Vec<u8> {
    let mut data = Vec::new();
    for url in urls {
        data.extend_from_slice(url.as_bytes());
        data.push(0);
    }
    data
}

fn decode(data: &[u8]) -> Vec<String> {
    data.split(|&byte| byte == 0)
        .filter(|url| !url.is_empty())
        .map(|url| String::from_utf8_lossy(url).into_owned())
        .collect()
}

/// True when another Zed took the request and this process must exit.
/// `urls` are this process's paths and URLs, already absolute: the other
/// instance has its own current directory. No URL brings it to the front.
pub fn handle_single_instance(opener: OpenListener, urls: Vec<String>) -> bool {
    let name = port_name();
    // Twice: a forward that finds a stale port removes it, and the claim
    // that follows then succeeds.
    for _ in 0..2 {
        match unsafe { zed_aros_instance_claim(name.as_ptr()) } {
            1 => {
                listen(opener);
                return false;
            }
            0 => {}
            _ => {
                log::warn!("single instance: no port, starting anyway");
                return false;
            }
        }
        let urls = if urls.is_empty() {
            vec!["zed://open".to_string()]
        } else {
            urls.clone()
        };
        let data = encode(&urls);
        match unsafe {
            zed_aros_instance_forward(name.as_ptr(), data.as_ptr().cast(), data.len() as c_ulong)
        } {
            0 => return true,
            1 => continue,
            2 => {
                eprintln!("Zed is running but does not answer");
                return true;
            }
            _ => {
                eprintln!("Zed is running; the request is too long to pass on");
                return true;
            }
        }
    }
    false
}

fn listen(opener: OpenListener) {
    let started = thread::Builder::new()
        .name("zed-instance".into())
        .spawn(move || {
            if unsafe { zed_aros_instance_listen() } != 0 {
                return;
            }
            let mut buffer = vec![0u8; REQUEST_CAPACITY];
            loop {
                let length = unsafe {
                    zed_aros_instance_next(buffer.as_mut_ptr().cast(), buffer.len() as c_ulong)
                };
                if length < 0 {
                    return;
                }
                let urls = decode(&buffer[..length as usize]);
                if !urls.is_empty() {
                    opener.open(RawOpenRequest {
                        urls,
                        ..Default::default()
                    });
                }
            }
        });
    if let Err(error) = started {
        log::warn!("single instance: no listener thread: {error}");
    }
}

