//! The browser's WebSocket to the multiplayer server, through the
//! `hoi6_net` plugin in web/index.html. Off the web (native builds,
//! tests) there is no connection.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub enum NetState {
    Connecting,
    Open,
    Closed,
}

#[cfg(target_arch = "wasm32")]
mod js {
    #[link(wasm_import_module = "env")]
    unsafe extern "C" {
        pub fn net_connect();
        pub fn net_disconnect();
        pub fn net_state() -> i32;
        pub fn net_server_state() -> i32;
        pub fn net_check_server();
        pub fn net_send(ptr: *const u8, len: u32);
        pub fn net_recv_len() -> i32;
        pub fn net_recv(ptr: *mut u8);
    }

    /// Lets the JS plugin check it matches this code.
    #[unsafe(no_mangle)]
    pub extern "C" fn hoi6_net_crate_version() -> u32 {
        3
    }
}

/// Opens the connection to `/ws` next to the page.
pub fn connect() {
    #[cfg(target_arch = "wasm32")]
    unsafe {
        js::net_connect()
    }
}

/// Closes the connection, dropping anything not yet received.
pub fn disconnect() {
    #[cfg(target_arch = "wasm32")]
    unsafe {
        js::net_disconnect()
    }
}

/// Whether the server answers, as the page last checked: `None` while
/// still checking, and off the web (native builds, tests).
pub fn server_up() -> Option<bool> {
    #[cfg(target_arch = "wasm32")]
    {
        match unsafe { js::net_server_state() } {
            0 => None,
            state => Some(state == 1),
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    None
}

/// Asks the page to check again whether the server answers; see
/// [`server_up`].
pub fn check_server() {
    #[cfg(target_arch = "wasm32")]
    unsafe {
        js::net_check_server()
    }
}

pub fn state() -> NetState {
    #[cfg(target_arch = "wasm32")]
    {
        match unsafe { js::net_state() } {
            0 => NetState::Connecting,
            1 => NetState::Open,
            _ => NetState::Closed,
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    NetState::Closed
}

pub fn send(bytes: &[u8]) {
    #[cfg(target_arch = "wasm32")]
    unsafe {
        js::net_send(bytes.as_ptr(), bytes.len() as u32)
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = bytes;
}

/// The next message from the server, if one has arrived.
pub fn recv() -> Option<Vec<u8>> {
    #[cfg(target_arch = "wasm32")]
    {
        let len = usize::try_from(unsafe { js::net_recv_len() }).ok()?;
        let mut buf = vec![0; len];
        unsafe { js::net_recv(buf.as_mut_ptr()) };
        Some(buf)
    }
    #[cfg(not(target_arch = "wasm32"))]
    None
}
