//! The multiplayer server: serves the web page and runs the one shared
//! game, which browsers join over a WebSocket at `/ws`.
//!
//! Usage: server PORT WEB_DIR
//!
//! The first player to connect is the host: they choose the map and
//! control pause and speed. If the host leaves, the next player who joined
//! takes over. Everyone else picks a free country; the AI plays the rest.
//! When the last player leaves, the game ends and the next player to join
//! chooses a new map.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::response::Response;
use axum::routing::get;
use futures_util::{SinkExt, StreamExt};
use hoi6_browser::game::Game;
use hoi6_browser::map::CountryId;
use hoi6_browser::protocol::{self, ClientMsg, ServerMsg, You};
use hoi6_browser::scenario::SCENARIOS;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use axum::http::{HeaderValue, header};
use tower_http::services::ServeDir;
use tower_http::set_header::SetResponseHeaderLayer;

/// How often the game advances and changes are sent out.
const TICK: Duration = Duration::from_millis(100);
/// How long a browser has to send its protocol version after connecting.
/// Pages from before the version check never send one.
const HELLO_TIMEOUT: Duration = Duration::from_secs(5);

struct Client {
    id: u64,
    tx: UnboundedSender<Vec<u8>>,
    country: Option<CountryId>,
    /// Needs every province owner in its next snapshot (just joined).
    needs_full: bool,
}

#[derive(Default)]
struct Server {
    game: Option<Game>,
    /// In the order they joined; the first is the host.
    clients: Vec<Client>,
    next_id: u64,
    /// Something changed that clients haven't been sent yet.
    dirty: bool,
}

type Shared = Arc<Mutex<Server>>;

impl Server {
    fn you(&self, index: usize) -> You {
        You {
            host: index == 0,
            country: self.clients[index].country,
        }
    }

    fn update_players(&mut self) {
        if let Some(game) = &mut self.game {
            game.players = self.clients.iter().filter_map(|c| c.country).collect();
        }
        self.dirty = true;
    }

    /// Sends every client what changed since the last call, or the lobby
    /// when there is no game yet.
    fn broadcast(&mut self) {
        let Some(game) = &mut self.game else {
            for (i, c) in self.clients.iter().enumerate() {
                let _ =
                    c.tx.send(protocol::encode(&ServerMsg::Lobby { host: i == 0 }));
            }
            self.dirty = false;
            return;
        };
        let changes = game.map.take_owner_changes();
        for i in 0..self.clients.len() {
            let you = self.you(i);
            let game = self.game.as_ref().expect("checked above");
            let c = &mut self.clients[i];
            let owners = (!c.needs_full).then_some(changes.as_slice());
            c.needs_full = false;
            let _ = c.tx.send(protocol::encode_snapshot(game, you, owners));
        }
        self.dirty = false;
    }

    fn handle(&mut self, id: u64, msg: ClientMsg) {
        let Some(index) = self.clients.iter().position(|c| c.id == id) else {
            return;
        };
        let host = index == 0;
        match msg {
            ClientMsg::ChooseMap(scenario) => {
                if host && self.game.is_none() && scenario < SCENARIOS.len() {
                    let mut game = Game::new(scenario);
                    game.map.track_owner_changes();
                    self.game = Some(game);
                    for c in &mut self.clients {
                        c.needs_full = true;
                    }
                    self.update_players();
                }
            }
            ClientMsg::ChooseCountry(country) => {
                let Some(game) = &self.game else { return };
                let exists = game.map.countries().any(|(c, _)| c == country);
                let taken = self.clients.iter().any(|c| c.country == Some(country));
                if exists && !taken && self.clients[index].country.is_none() {
                    self.clients[index].country = Some(country);
                    self.update_players();
                }
            }
            ClientMsg::Command(command) => {
                let country = self.clients[index].country;
                let Some(game) = &mut self.game else { return };
                if command.is_clock() {
                    if host {
                        game.apply(country.unwrap_or(CountryId::from_raw(0)), command);
                        self.dirty = true;
                    }
                } else if let Some(country) = country {
                    game.apply(country, command);
                    self.dirty = true;
                }
            }
        }
    }
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, port, web_dir] = args.as_slice() else {
        eprintln!("Usage: {} PORT WEB_DIR", args[0]);
        std::process::exit(1);
    };
    let port: u16 = port.parse().unwrap_or_else(|_| {
        eprintln!("bad port {port:?}");
        std::process::exit(1);
    });

    let shared: Shared = Arc::default();
    tokio::spawn(run_game(shared.clone()));

    // Browsers check with the server on every load whether a file changed
    // (cheap when it hasn't), so nobody keeps running an old build after
    // an update; it would be refused by the version check anyway.
    let no_cache = SetResponseHeaderLayer::overriding(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache"),
    );
    let app = Router::new()
        .route("/ws", get(join))
        .fallback_service(ServeDir::new(web_dir))
        .layer(no_cache)
        .with_state(shared);
    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .unwrap_or_else(|e| {
            eprintln!("can't listen on {addr}: {e}");
            std::process::exit(1);
        });
    println!("Serving on http://localhost:{port}");
    axum::serve(listener, app).await.expect("server runs");
}

/// Advances the game in real time and sends changes out.
async fn run_game(shared: Shared) {
    let mut interval = tokio::time::interval(TICK);
    let mut last = Instant::now();
    loop {
        interval.tick().await;
        let now = Instant::now();
        let dt = (now - last).as_secs_f32();
        last = now;
        let mut server = shared.lock().expect("not poisoned");
        if let Some(game) = &mut server.game {
            if game.advance(dt) > 0 {
                server.dirty = true;
            }
        }
        if server.dirty {
            server.broadcast();
        }
    }
}

async fn join(ws: WebSocketUpgrade, State(shared): State<Shared>) -> Response {
    ws.on_upgrade(move |socket| play(socket, shared))
}

/// One player's connection, from joining to leaving.
async fn play(socket: WebSocket, shared: Shared) {
    let (mut sink, mut stream) = socket.split();
    // The browser must run the same version as the server, or the
    // messages would be misread; tell it to reload otherwise.
    let hello = tokio::time::timeout(HELLO_TIMEOUT, stream.next()).await;
    let current = matches!(
        hello,
        Ok(Some(Ok(Message::Binary(ref bytes))))
            if protocol::decode::<u64>(bytes) == Some(protocol::version())
    );
    if !current {
        let outdated = protocol::encode(&ServerMsg::Outdated);
        let _ = sink.send(Message::Binary(outdated.into())).await;
        let _ = sink.close().await;
        println!("refused a browser running another version");
        return;
    }
    let (tx, mut rx) = unbounded_channel::<Vec<u8>>();
    let id = {
        let mut server = shared.lock().expect("not poisoned");
        let id = server.next_id;
        server.next_id += 1;
        server.clients.push(Client {
            id,
            tx,
            country: None,
            needs_full: true,
        });
        server.dirty = true;
        println!("player {id} joined ({} connected)", server.clients.len());
        id
    };

    let sender = tokio::spawn(async move {
        while let Some(bytes) = rx.recv().await {
            if sink.send(Message::Binary(bytes.into())).await.is_err() {
                break;
            }
        }
    });
    while let Some(Ok(msg)) = stream.next().await {
        let Message::Binary(bytes) = msg else {
            continue;
        };
        if let Some(msg) = protocol::decode::<ClientMsg>(&bytes) {
            shared.lock().expect("not poisoned").handle(id, msg);
        }
    }
    sender.abort();

    let mut server = shared.lock().expect("not poisoned");
    server.clients.retain(|c| c.id != id);
    // The last player out ends the game; the next host picks a new map.
    if server.clients.is_empty() && server.game.take().is_some() {
        println!("game ended");
    }
    server.update_players();
    println!("player {id} left ({} connected)", server.clients.len());
}
