//! One blocking td_receive loop routes native events to independent clients.
use std::{
    collections::HashMap,
    ffi::CStr,
    path::PathBuf,
    sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError},
    thread,
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use tokio::{
    runtime::Handle,
    sync::{mpsc, oneshot},
};

use crate::{ClientError, TelegramBackend, ffi};

const POLL: Duration = Duration::from_millis(100);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(10);
const CAPACITY: usize = 256;
const EXTRA_KEY: &str = "exd_call";
static ROUTER: OnceLock<Result<TdRouter, ClientError>> = OnceLock::new();

#[derive(Debug)]
/// Receipt from a native shutdown. An unused handle has no native state.
pub struct CloseReport {
    /// The actual authorizationStateClosed update, including its client ID.
    pub authorization: Option<Value>,
}

struct Route {
    dir: Option<PathBuf>,
    id: Option<i32>,
    events: mpsc::Sender<Value>,
    closed: Option<oneshot::Sender<Result<CloseReport, ClientError>>>,
    calls: HashMap<u64, oneshot::Sender<Value>>,
    closing: Option<(Instant, Option<ClientError>)>,
}

#[derive(Default)]
struct State {
    routes: HashMap<u64, Route>,
    native: HashMap<i32, u64>,
    sequence: u64,
}
impl State {
    fn next(&mut self) -> u64 {
        self.sequence += 1;
        self.sequence
    }

    fn finish(&mut self, slot: u64, result: Result<CloseReport, ClientError>) {
        if let Some(route) = self.routes.remove(&slot) {
            if let Some(id) = route.id {
                self.native.remove(&id);
            }
            let result = match route.closing.and_then(|(_, error)| error) {
                Some(error) => Err(error),
                None => result,
            };
            if let Some(closed) = route.closed {
                let _ = closed.send(result);
            }
        }
    }
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    active: Condvar,
}

/// The only owner of the TDLib process-wide receive loop.
#[derive(Clone)]
pub struct TdRouter(Arc<Shared>);

impl TdRouter {
    /// Get the process singleton, starting its receiver with low-verbosity logging.
    pub fn global() -> Result<&'static Self, ClientError> {
        ROUTER
            .get_or_init(|| {
                ffi::set_log_verbosity(1)?;
                let router = Self(Arc::default());
                let receiver = router.clone();
                thread::Builder::new()
                    .name("exd-td-receive".into())
                    .spawn(move || receiver.run())?;
                Ok(router)
            })
            .as_ref()
            .map_err(|e| ClientError::RouterStart(e.to_string()))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Create an unstarted client for pre-authentication calls.
    pub fn open(&self) -> TdClient {
        self.allocate(None)
            .expect("an ephemeral client needs no directory lease")
    }

    pub(crate) fn open_account(&self, dir: PathBuf) -> Result<TdClient, ClientError> {
        self.allocate(Some(dir))
    }

    fn allocate(&self, dir: Option<PathBuf>) -> Result<TdClient, ClientError> {
        let (tx, events) = mpsc::channel(CAPACITY);
        let (closed, completion) = oneshot::channel();
        let mut state = self.state();
        if dir.is_some() && state.routes.values().any(|entry| entry.dir == dir) {
            return Err(ClientError::AccountInUse);
        }
        let slot = state.next();
        state.routes.insert(
            slot,
            Route {
                dir,
                id: None,
                events: tx,
                closed: Some(closed),
                calls: HashMap::new(),
                closing: None,
            },
        );
        Ok(TdClient {
            router: self.clone(),
            slot,
            events,
            completion: Some(completion),
        })
    }

    fn send(
        &self,
        slot: u64,
        request: &CStr,
        waiter: Option<(u64, oneshot::Sender<Value>)>,
    ) -> Result<(), ClientError> {
        let mut guard = self.state();
        let State { routes, native, .. } = &mut *guard;
        let route = routes.get_mut(&slot).ok_or(ClientError::Stopped)?;
        if route.closing.is_some() {
            return Err(ClientError::Stopped);
        }
        if let Some((key, reply)) = waiter {
            if route.calls.len() >= CAPACITY {
                return Err(ClientError::PendingLimit);
            }
            route.calls.insert(key, reply);
        }
        let id = *route.id.get_or_insert_with(|| {
            let id = ffi::create();
            native.insert(id, slot);
            id
        });
        ffi::send(id, request);
        self.0.active.notify_one();
        Ok(())
    }

    fn close(&self, slot: u64) {
        let mut state = self.state();
        let Some(route) = state.routes.get_mut(&slot) else {
            return;
        };
        if route.id.is_none() {
            state.finish(
                slot,
                Ok(CloseReport {
                    authorization: None,
                }),
            );
        } else {
            begin_close(route, None);
        }
    }

    fn run(&self) {
        loop {
            let mut state = self.state();
            if state.native.is_empty() {
                drop(
                    self.0
                        .active
                        .wait_while(state, |state| state.native.is_empty())
                        .unwrap_or_else(PoisonError::into_inner),
                );
                continue;
            }
            let now = Instant::now();
            for route in state.routes.values_mut() {
                // Retain the native route and its directory lease until TDLib
                // actually closes, even if the caller's wait has expired.
                if route
                    .closing
                    .as_ref()
                    .is_some_and(|(deadline, _)| *deadline <= now)
                    && let Some(closed) = route.closed.take()
                {
                    let _ = closed.send(Err(ClientError::CloseTimeout));
                }
            }
            drop(state);

            match ffi::receive(POLL) {
                Ok(Some(value)) => self.dispatch(value),
                Ok(None) => {}
                Err(_) => {
                    // Corrupt native input cannot be associated safely with an account.
                    for route in self.state().routes.values_mut() {
                        begin_close(route, Some(ClientError::InvalidResponse));
                    }
                }
            }
        }
    }

    fn dispatch(&self, event: Value) {
        let Some(id) = event["@client_id"]
            .as_i64()
            .and_then(|id| i32::try_from(id).ok())
        else {
            return;
        };
        let mut state = self.state();
        let Some(slot) = state.native.get(&id).copied() else {
            return;
        };
        let Some(route) = state.routes.get_mut(&slot) else {
            return;
        };
        if event["@type"] == "updateAuthorizationState"
            && event["authorization_state"]["@type"] == "authorizationStateClosed"
        {
            let _ = route.events.try_send(event.clone());
            state.finish(
                slot,
                Ok(CloseReport {
                    authorization: Some(event),
                }),
            );
        } else if route.closing.is_none() {
            if let Some(key) = event["@extra"][EXTRA_KEY].as_u64() {
                if let Some(reply) = route.calls.remove(&key) {
                    let _ = reply.send(event);
                }
            } else {
                match route.events.try_send(event) {
                    Ok(()) => {}
                    Err(mpsc::error::TrySendError::Full(_)) => {
                        begin_close(route, Some(ClientError::EventOverflow));
                    }
                    Err(mpsc::error::TrySendError::Closed(_)) => begin_close(route, None),
                }
            }
        }
    }
}

fn begin_close(route: &mut Route, error: Option<ClientError>) {
    if let Some(id) = route.id.filter(|_| route.closing.is_none()) {
        route.calls.clear();
        route.closing = Some((Instant::now() + CLOSE_TIMEOUT, error));
        ffi::send(id, c"{\"@type\":\"close\"}");
    }
}

#[derive(Clone)]
pub(crate) struct RequestSlot {
    router: TdRouter,
    slot: u64,
}
impl RequestSlot {
    pub async fn call(&self, mut request: Value, timeout: Duration) -> Result<Value, ClientError> {
        if validate(&request)? == "close" || request.get("@extra").is_some() {
            return Err(ClientError::InvalidRequest);
        }
        let key = self.router.state().next();
        request["@extra"] = json!({(EXTRA_KEY): key});
        let (reply, response) = oneshot::channel();
        let _pending = Pending { client: self, key };
        self.router
            .send(self.slot, &ffi::serialize(&request)?, Some((key, reply)))?;
        tokio::time::timeout(timeout, response)
            .await
            .map_err(|_| ClientError::CallTimeout)?
            .map_err(|_| ClientError::Stopped)
    }
}

struct Pending<'a> {
    client: &'a RequestSlot,
    key: u64,
}
impl Drop for Pending<'_> {
    fn drop(&mut self) {
        if let Some(route) = self.client.router.state().routes.get_mut(&self.client.slot) {
            route.calls.remove(&self.key);
        }
    }
}

/// Handle to one TDLib client. Await close to receive the native shutdown receipt.
pub struct TdClient {
    router: TdRouter,
    slot: u64,
    events: mpsc::Receiver<Value>,
    completion: Option<oneshot::Receiver<Result<CloseReport, ClientError>>>,
}

impl TdClient {
    /// Open an ephemeral client on the process-wide router. The supplied
    /// runtime remains the caller's runtime for work using the async interface.
    pub fn open(_runtime: &Handle) -> Result<Self, ClientError> {
        Ok(TdRouter::global()?.open())
    }

    pub(crate) fn requests(&self) -> RequestSlot {
        RequestSlot {
            router: self.router.clone(),
            slot: self.slot,
        }
    }

    /// Native identifier, allocated with the first request.
    pub fn id(&self) -> Option<i32> {
        self.router.state().routes.get(&self.slot)?.id
    }
}

impl Drop for TdClient {
    fn drop(&mut self) {
        self.router.close(self.slot);
    }
}

impl TelegramBackend for TdClient {
    fn send(&self, request: &Value) -> Result<(), ClientError> {
        let ty = validate(request)?;
        if request["@extra"].get(EXTRA_KEY).is_some() {
            return Err(ClientError::InvalidRequest);
        }
        if ty == "close" {
            self.router.close(self.slot);
            return Ok(());
        }
        self.router.send(self.slot, &ffi::serialize(request)?, None)
    }

    async fn call(&self, request: Value, timeout: Duration) -> Result<Value, ClientError> {
        self.requests().call(request, timeout).await
    }

    async fn receive(&mut self) -> Option<Value> {
        self.events.recv().await
    }

    async fn close(mut self) -> Result<CloseReport, ClientError> {
        self.router.close(self.slot);
        self.completion
            .take()
            .ok_or(ClientError::Stopped)?
            .await
            .map_err(|_| ClientError::Stopped)?
    }
}

fn validate(request: &Value) -> Result<&str, ClientError> {
    request["@type"]
        .as_str()
        .filter(|ty| !ty.is_empty() && request.get("@client_id").is_none())
        .ok_or(ClientError::InvalidRequest)
}
