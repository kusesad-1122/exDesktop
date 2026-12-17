//! Each route has one refill worker. Only unused WebSockets may be pooled:
//! after sending an obfuscated2 init the CTR state belongs to one client.
use super::{
    upstream::{self, Dialer, Socket, UpstreamTransport},
    wire::{Client, Route},
};
use std::{
    collections::{HashMap, VecDeque},
    io,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{Mutex, mpsc, oneshot},
    task::JoinSet,
    time::{Instant, timeout},
};

const LIFETIME: Duration = Duration::from_secs(120);
type Request = oneshot::Sender<io::Result<Socket>>;
#[derive(Default)]
struct Workers {
    routes: HashMap<Route, mpsc::Sender<Request>>,
    tasks: JoinSet<()>,
}
pub(crate) struct Pool {
    dialer: Arc<Dialer>,
    workers: Mutex<Workers>,
    pub hits: Arc<AtomicUsize>,
}

impl Pool {
    pub fn new(dialer: Dialer) -> Self {
        Self {
            dialer: Arc::new(dialer),
            workers: Mutex::default(),
            hits: Arc::default(),
        }
    }
    async fn worker(&self, r: Route) -> mpsc::Sender<Request> {
        let mut workers = self.workers.lock().await;
        if let Some(tx) = workers.routes.get(&r) {
            return tx.clone();
        }
        let (tx, rx) = mpsc::channel(32);
        workers.routes.insert(r, tx.clone());
        workers
            .tasks
            .spawn(serve(r, self.dialer.clone(), rx, self.hits.clone()));
        tx
    }
    pub async fn warm(&self) {
        let config = &self.dialer.config;
        if config.pool_size == 0 {
            return;
        }
        let dcs = if config.dc_ip.is_empty() {
            vec![2, 4]
        } else {
            config.dc_ip.keys().copied().collect()
        };
        for dc in dcs {
            self.worker(Route {
                dc,
                media: false,
                test: false,
            })
            .await;
        }
    }
    pub async fn close(&self) {
        let mut workers = self.workers.lock().await;
        workers.routes.clear();
        while workers.tasks.join_next().await.is_some() {}
    }
    async fn take(&self, r: Route) -> io::Result<Socket> {
        let (tx, rx) = oneshot::channel();
        self.worker(r)
            .await
            .send(tx)
            .await
            .map_err(|_| io::ErrorKind::BrokenPipe)?;
        rx.await.map_err(|_| io::ErrorKind::BrokenPipe)?
    }
}
impl UpstreamTransport for Pool {
    async fn forward(&self, client: Client) -> io::Result<()> {
        let ws = timeout(Duration::from_secs(30), self.take(client.route)).await??;
        upstream::bridge(client, ws).await
    }
}

fn stale(ws: &mut Socket) -> bool {
    use futures_util::{FutureExt, StreamExt};
    // Let rustls process post-handshake session tickets. Reading from the raw
    // TCP socket here would corrupt its TLS record sequence.
    ws.next().now_or_never().is_some()
}

async fn serve(
    route: Route,
    dialer: Arc<Dialer>,
    mut requests: mpsc::Receiver<Request>,
    hits: Arc<AtomicUsize>,
) {
    let limit = usize::from(dialer.config.pool_size);
    let mut idle: VecDeque<(Instant, Socket)> = VecDeque::new();
    let mut waiting: VecDeque<Request> = VecDeque::new();
    let mut failures = 0u32;
    let mut retry = Instant::now();
    let mut tick = tokio::time::interval(Duration::from_secs(5));
    let mut connecting = JoinSet::new();
    loop {
        if requests.is_closed() {
            break;
        }
        idle.retain_mut(|(at, ws)| at.elapsed() < LIFETIME && !stale(ws));
        waiting.retain(|request| !request.is_closed());
        while !waiting.is_empty() && !idle.is_empty() {
            let request = waiting.pop_front().expect("nonempty queue");
            let (_, ws) = idle.pop_front().expect("nonempty pool");
            if request.send(Ok(ws)).is_ok() {
                hits.fetch_add(1, Ordering::Relaxed);
            }
        }
        if connecting.is_empty()
            && (idle.len() < limit || !waiting.is_empty())
            && Instant::now() >= retry
        {
            let dialer = dialer.clone();
            connecting.spawn(async move { dialer.connect(route).await });
        }
        let recovering = failures > 0 && connecting.is_empty() && limit > 0 && idle.len() < limit;
        tokio::select! {
            request = requests.recv(), if waiting.len() < 32 => {
                let Some(request) = request else { break };
                if idle.is_empty() && Instant::now() < retry {
                    let _ = request.send(Err(io::ErrorKind::ConnectionRefused.into()));
                } else {
                    waiting.push_back(request);
                }
            }
            Some(result) = connecting.join_next(), if !connecting.is_empty() => {
                match result {
                    Ok(Ok(ws)) => {
                        failures = 0;
                        if let Some(request) = waiting.pop_front() {
                            let _ = request.send(Ok(ws));
                        } else if limit > 0 {
                            idle.push_back((Instant::now(), ws));
                        }
                    }
                    _ => {
                        let delay = (1u64 << failures.min(12)).min(3600);
                        retry = Instant::now() + Duration::from_secs(delay);
                        failures = failures.saturating_add(1);
                        for request in waiting.drain(..) {
                            let _ = request.send(Err(io::ErrorKind::ConnectionRefused.into()));
                        }
                    }
                }
            }
            _ = tokio::time::sleep_until(retry), if recovering => {}
            _ = tick.tick() => {}
        }
    }
    connecting.shutdown().await;
}
