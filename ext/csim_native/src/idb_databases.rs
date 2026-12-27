// Indexed Database's databases (§2.1-2.4), one registry for the process: each named by the driver session's partition,
// a storage key (its top-level site and origin: realm_location.rs `storage_key`) and its name, with its version, its object stores' schema and records (idb.rs), its
// connections, its transactions and their order, and the queue its open and delete requests wait in — so every realm
// and worker of a session reads the same database, and a page reloaded finds what the last one wrote.
//
// Who asks is an AGENT (agents.rs): a realm of an isolate, gone with its realm, and its connections with it
// (`agent_gone`). What the registry owes an agent — an event to fire at one of its connections, a request of its
// answered, a transaction of its started — is a notice of its (kinds 1-8 below). The bindings (idb.js) keep the
// requests and events, a transaction's state between its events and its requests' order, key conversion and key paths.

use std::collections::{BTreeMap, HashMap, VecDeque};
use rustc_hash::FxHashMap;
use std::sync::{LazyLock, Mutex, MutexGuard};

use crate::agents::{agent_of, tell};
use crate::dom::register;
use crate::idb::{name_arg, name_value, KeyPath, Store};

pub(crate) type Name = Vec<u16>;

// What names a database: the session's partition, the storage key, its name.
#[derive(Clone, PartialEq, Eq, Hash, Debug, Default)]
pub(crate) struct DbKey {
    partition: u64,
    storage: String,
    name: Name,
}

// A database: its version, its object stores by name (each a store's number), its connections not yet closed and its
// transactions not yet finished, each in the order made — and, while an upgrade runs, what it began from.
struct Database {
    version: f64,
    stores: BTreeMap<Name, u32>,
    connections: Vec<u32>,
    transactions: Vec<u32>,
    upgrade: Option<Upgrade>,
}

// An upgrade transaction's start: the version, the store names and every store as they were — which an abort puts back —
// and the stores it made (each kept, deleted or not, for the requests queued before its deletion, until it ends).
struct Upgrade {
    tx: u32,
    version: f64,
    stores: BTreeMap<Name, u32>,
    saved: FxHashMap<u32, Store>,
    made: Vec<u32>,
}

// A connection: its database, its agent, its version and store names (as of its open, or its own upgrade), whether its
// close is pending, and whether it is closed.
struct Connection {
    db: DbKey,
    agent: u64,
    version: f64,
    store_names: Vec<Name>,
    close_pending: bool,
    closed: bool,
}

// A transaction: its connection, its scope (store names, sorted), its mode, whether it started — and its lifecycle
// (§2.7): its state, its requests in order (the agent's numbers for them, whose operations the bindings hold), whether one
// is running (a task of it queued), whether its commit is finishing (its `complete` task queued), and whether it may
// commit by itself, inactive with every request done — an upgrade transaction only after its `upgradeneeded`, whose
// listeners are where its requests come from.
struct Transaction {
    conn: u32,
    db: DbKey,
    scope: Vec<Name>,
    mode: u32,
    started: bool,
    state: u32,
    requests: VecDeque<u32>,
    running: bool,
    finishing: bool,
    armed: bool,
}
impl Transaction {
    fn new(conn: u32, db: DbKey, scope: Vec<Name>, mode: u32, started: bool) -> Transaction {
        let upgrade = mode == VERSIONCHANGE;
        let state = if upgrade { INACTIVE } else { ACTIVE };
        Transaction { conn, db, scope, mode, started, state, requests: VecDeque::new(), running: false, finishing: false, armed: !upgrade }
    }
    // Every request done: none running, none waiting.
    fn processed(&self) -> bool {
        !self.running && self.requests.is_empty()
    }
}
// A transaction's states.
const ACTIVE: u32 = 0;
const INACTIVE: u32 = 1;
const COMMITTING: u32 = 2;
const FINISHED: u32 = 3;
// What a lifecycle step asks the bindings to do next (`steps`' bits): queue a task running its next request, queue the
// task finishing its commit.
const RUN_NEXT: u32 = 1;
const FINISH_COMMIT: u32 = 2;
const READONLY: u32 = 0;
const VERSIONCHANGE: u32 = 2;

// An open or a delete request waiting in its database's queue: its agent and the agent's number for it, what it asks,
// and how far it got — the connection an open made, the connections it waits for, those a `versionchange` event is
// still to fire at, and the version it upgrades to.
struct Pending {
    id: u32,
    agent: u64,
    request: u32,
    open: Option<Option<f64>>,
    conn: Option<u32>,
    waiting: Vec<u32>,
    unacked: Vec<u32>,
    blocked: bool,
    version: f64,
}

// What an agent is told (agents.rs `Notice`), by kind, each with up to four numbers (NaN: null).
// `versionchange` at a connection: [connection, old version, new version].
const VERSION_CHANGE: u32 = 1;
// `blocked` at a request: [request, old version, new version].
const BLOCKED: u32 = 2;
// An upgrade begun for an open request: [request, connection, transaction, old version].
const UPGRADE: u32 = 3;
// An open request's connection: [request, connection].
const OPENED: u32 = 4;
// An open request refused, a VersionError: [request, the version asked, the database's].
const OPEN_REFUSED: u32 = 5;
// A delete request done: [request, the old version].
const DELETED: u32 = 6;
// A queued request's turn: [its entry].
const TURN: u32 = 7;
// A transaction started: [transaction].
const STARTED: u32 = 8;

#[derive(Default)]
pub(crate) struct Registry {
    next: u32,
    pub(crate) stores: FxHashMap<u32, Store>,
    databases: HashMap<DbKey, Database>,
    queues: HashMap<DbKey, VecDeque<Pending>>,
    connections: FxHashMap<u32, Connection>,
    transactions: FxHashMap<u32, Transaction>,
    // (…the cursors the transactions opened, each gone with its transaction: idb.rs `Cursor`)
    pub(crate) cursors: FxHashMap<u32, crate::idb::Cursor>,
}

static REGISTRY: LazyLock<Mutex<Registry>> = LazyLock::new(|| Mutex::new(Registry::default()));

// The registry, held for one op (no V8 call is made while it is).
pub(crate) fn lock() -> MutexGuard<'static, Registry> {
    REGISTRY.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Registry {
    pub(crate) fn next_id(&mut self) -> u32 {
        self.next = self.next.wrapping_add(1);
        self.next
    }

    // ── Liveness ──
    // Whether store `id` is one of its database's now.
    pub(crate) fn store_live(&self, id: u32) -> bool {
        let Some(st) = self.stores.get(&id) else { return false };
        self.databases.get(&st.db).is_some_and(|db| db.stores.get(&st.name) == Some(&id))
    }

    // ── The connection queue ──
    // Request `request` of `agent` queued behind the others for its database — its turn a task later where it is first.
    fn enqueue(&mut self, key: DbKey, agent: u64, request: u32, open: Option<Option<f64>>) {
        let id = self.next_id();
        let queue = self.queues.entry(key).or_default();
        queue.push_back(Pending { id, agent, request, open, conn: None, waiting: Vec::new(), unacked: Vec::new(), blocked: false, version: 0.0 });
        if queue.len() == 1 {
            tell(agent, TURN, [f64::from(id), 0.0, 0.0, 0.0], true);
        }
    }
    fn queue_of(&self, entry: u32) -> Option<DbKey> {
        self.queues.iter().find(|(_, q)| q.front().is_some_and(|p| p.id == entry)).map(|(k, _)| k.clone())
    }
    // The first request of a queue run: "open a database connection" or "delete a database" up to where it waits.
    fn turn(&mut self, entry: u32) {
        let Some(key) = self.queue_of(entry) else { return };
        let (agent, request, open) = {
            let p = &self.queues[&key][0];
            (p.agent, p.request, p.open)
        };
        match open {
            Some(asked) => {
                let existed = self.databases.contains_key(&key);
                let db = self.databases.entry(key.clone()).or_insert_with(|| Database {
                    version: 0.0,
                    stores: BTreeMap::new(),
                    connections: Vec::new(),
                    transactions: Vec::new(),
                    upgrade: None,
                });
                let version = asked.unwrap_or(if existed { db.version } else { 1.0 });
                if db.version > version {
                    let current = db.version;
                    tell(agent, OPEN_REFUSED, [f64::from(request), version, current, 0.0], false);
                    return self.finish(&key);
                }
                let conn = self.next_id();
                let db = self.databases.get_mut(&key).expect("just made");
                db.connections.push(conn);
                let store_names = db.stores.keys().cloned().collect();
                let current = db.version;
                self.connections.insert(conn, Connection { db: key.clone(), agent, version: current, store_names, close_pending: false, closed: false });
                if current == version {
                    tell(agent, OPENED, [f64::from(request), f64::from(conn), 0.0, 0.0], false);
                    return self.finish(&key);
                }
                let p = self.queues.get_mut(&key).and_then(VecDeque::front_mut).expect("its turn");
                p.conn = Some(conn);
                p.version = version;
                self.wait_for_connections(&key);
            }
            None => {
                if !self.databases.contains_key(&key) {
                    tell(agent, DELETED, [f64::from(request), 0.0, 0.0, 0.0], false);
                    return self.finish(&key);
                }
                self.wait_for_connections(&key);
            }
        }
    }
    // The database's other connections each told `versionchange` (one whose close is pending not) — what the first
    // request waits for to be fired before it decides on `blocked`.
    fn wait_for_connections(&mut self, key: &DbKey) {
        let Some(db) = self.databases.get(key) else { return };
        let p = &self.queues[key][0];
        let old = db.version;
        let new = if p.open.is_some() { p.version } else { f64::NAN };
        let others: Vec<u32> = db.connections.iter().copied().filter(|c| Some(*c) != p.conn).collect();
        let mut unacked = Vec::new();
        for &c in &others {
            let Some(conn) = self.connections.get(&c) else { continue };
            if !conn.close_pending {
                let agent = conn.agent;
                tell(agent, VERSION_CHANGE, [f64::from(c), old, new, 0.0], false);
                unacked.push(c);
            }
        }
        let p = self.queues.get_mut(key).and_then(VecDeque::front_mut).expect("its turn");
        p.waiting = others;
        let none = unacked.is_empty();
        p.unacked = unacked;
        if none {
            self.after_versionchange(key);
        }
    }
    // Every `versionchange` fired: `blocked` at the request where a connection is still open — and the request goes on
    // once none is (`closed`).
    fn after_versionchange(&mut self, key: &DbKey) {
        let open = self.still_open(key);
        let Some(db) = self.databases.get(key) else { return };
        let old = db.version;
        let p = self.queues.get_mut(key).and_then(VecDeque::front_mut).expect("its turn");
        if open {
            p.blocked = true;
            let new = if p.open.is_some() { p.version } else { f64::NAN };
            let (agent, request) = (p.agent, p.request);
            tell(agent, BLOCKED, [f64::from(request), old, new, 0.0], true);
        } else {
            self.proceed(key, false);
        }
    }
    fn still_open(&self, key: &DbKey) -> bool {
        let p = &self.queues[key][0];
        p.waiting.iter().any(|c| self.connections.get(c).is_some_and(|c| !c.closed))
    }
    // The waiting over: an open's upgrade begun, a delete's database gone — a task later where a close ended the wait.
    fn proceed(&mut self, key: &DbKey, later: bool) {
        // (…none for a request whose agent is gone)
        if self.queues[key].front().is_some_and(|p| !crate::agents::live(p.agent)) {
            return self.finish(key);
        }
        let p = self.queues.get_mut(key).and_then(VecDeque::front_mut).expect("its turn");
        p.waiting.clear();
        p.blocked = false;
        let (agent, request, conn, version, open) = (p.agent, p.request, p.conn, p.version, p.open.is_some());
        if open {
            let Some(conn) = conn else { return };
            let tx = self.next_id();
            let Some(db) = self.databases.get_mut(key) else { return };
            let old = db.version;
            let saved = db.stores.values().filter_map(|id| self.stores.get(id).map(|st| (*id, st.clone()))).collect();
            db.upgrade = Some(Upgrade { tx, version: old, stores: db.stores.clone(), saved, made: Vec::new() });
            db.version = version;
            let scope: Vec<Name> = db.stores.keys().cloned().collect();
            db.transactions.push(tx);
            if let Some(c) = self.connections.get_mut(&conn) {
                c.version = version;
            }
            self.transactions.insert(tx, Transaction::new(conn, key.clone(), scope, VERSIONCHANGE, true));
            tell(agent, UPGRADE, [f64::from(request), f64::from(conn), f64::from(tx), old], later);
        } else {
            let Some(db) = self.databases.remove(key) else { return };
            for id in db.stores.values() {
                self.stores.remove(id);
            }
            tell(agent, DELETED, [f64::from(request), db.version, 0.0, 0.0], later);
            self.finish(key);
        }
    }
    // The first request done: the next one's turn a task later.
    fn finish(&mut self, key: &DbKey) {
        let Some(queue) = self.queues.get_mut(key) else { return };
        queue.pop_front();
        match queue.front() {
            Some(next) => {
                let (agent, id) = (next.agent, next.id);
                tell(agent, TURN, [f64::from(id), 0.0, 0.0, 0.0], true);
            }
            None => {
                self.queues.remove(key);
            }
        }
    }
    // A `versionchange` fired at connection `conn` — or none to fire, its agent gone.
    fn ack(&mut self, conn: u32) {
        let Some(key) = self.connections.get(&conn).map(|c| c.db.clone()) else { return };
        let Some(p) = self.queues.get_mut(&key).and_then(VecDeque::front_mut) else { return };
        if !p.unacked.contains(&conn) {
            return;
        }
        p.unacked.retain(|&c| c != conn);
        if p.unacked.is_empty() {
            self.after_versionchange(&key);
        }
    }

    // ── Connections ──
    // "Close a database connection": closing at once, closed once its transactions are done.
    fn close(&mut self, conn: u32) {
        let Some(c) = self.connections.get_mut(&conn) else { return };
        c.close_pending = true;
        let busy = self.transactions.values().any(|t| t.conn == conn);
        if !busy {
            self.closed(conn);
        }
    }
    fn closed(&mut self, conn: u32) {
        let Some(c) = self.connections.get_mut(&conn) else { return };
        if c.closed {
            return;
        }
        c.closed = true;
        let key = c.db.clone();
        if let Some(db) = self.databases.get_mut(&key) {
            db.connections.retain(|&x| x != conn);
        }
        // (…a request waiting for it to close goes on, a task later)
        let waits = self.queues.get(&key).and_then(VecDeque::front).is_some_and(|p| p.blocked && p.waiting.contains(&conn));
        if waits && !self.still_open(&key) {
            self.proceed(&key, true);
        }
    }

    // ── Transactions ──
    // The database's transactions started as each may: none overlapping an earlier one still running or waiting, where
    // either writes — each agent told of its own, but of `quiet`, which its maker reads off it.
    fn schedule(&mut self, key: &DbKey, quiet: Option<u32>) {
        let Some(db) = self.databases.get(key) else { return };
        let order = db.transactions.clone();
        for (i, &tx) in order.iter().enumerate() {
            let Some(t) = self.transactions.get(&tx) else { continue };
            if t.started {
                continue;
            }
            let blocked = order[..i].iter().any(|e| self.transactions.get(e).is_some_and(|e| conflicts(e, t)));
            if blocked {
                continue;
            }
            let agent = self.connections.get(&t.conn).map(|c| c.agent);
            if let Some(t) = self.transactions.get_mut(&tx) {
                t.started = true;
            }
            if let Some(agent) = agent.filter(|_| quiet != Some(tx)) {
                tell(agent, STARTED, [f64::from(tx), 0.0, 0.0, 0.0], false);
            }
        }
    }
    // ── A transaction's lifecycle ──
    // What it asks of the bindings once something moved: a run of its next request where it started, none runs and one
    // waits; and — a started transaction inactive and armed with every request done committing — the task finishing a
    // commit where it is committing with every request done, none queued yet ("commit a transaction": no request made
    // after, `complete` a task later).
    fn steps(&mut self, tx: u32) -> u32 {
        let Some(t) = self.transactions.get_mut(&tx) else { return 0 };
        let mut asks = 0;
        if t.started && !t.running && t.state != FINISHED && !t.requests.is_empty() {
            t.running = true;
            asks |= RUN_NEXT;
        }
        if t.state == INACTIVE && t.started && t.armed && t.processed() {
            t.state = COMMITTING;
        }
        if t.state == COMMITTING && t.started && t.processed() && !t.finishing {
            t.finishing = true;
            asks |= FINISH_COMMIT;
        }
        asks
    }
    // "Abort a transaction": finished at once, what it wrote put back, its waiting requests handed back to be failed —
    // None where it had finished.
    fn abort(&mut self, tx: u32) -> Option<Vec<u32>> {
        let t = self.transactions.get_mut(&tx).filter(|t| t.state != FINISHED)?;
        t.state = FINISHED;
        let unprocessed = t.requests.drain(..).collect();
        crate::idb::undo_transaction(self, tx);
        Some(unprocessed)
    }

    // A transaction finished: gone from its database's schedule — which may start the next — and its connection closed
    // where that waited on it.
    fn finished(&mut self, tx: u32) {
        self.cursors.retain(|_, c| c.tx != tx);
        let Some(t) = self.transactions.remove(&tx) else { return };
        if let Some(db) = self.databases.get_mut(&t.db) {
            db.transactions.retain(|&x| x != tx);
        }
        let closing = self.connections.get(&t.conn).is_some_and(|c| c.close_pending && !c.closed);
        if closing && !self.transactions.values().any(|o| o.conn == t.conn) {
            self.closed(t.conn);
        }
        self.schedule(&t.db, None);
    }
    // An upgrade committed: what it began from let go — the stores it deleted with it.
    fn upgrade_committed(&mut self, tx: u32) {
        let Some(key) = self.transactions.get(&tx).map(|t| t.db.clone()) else { return };
        let Some(db) = self.databases.get_mut(&key) else { return };
        let Some(upgrade) = db.upgrade.take_if(|u| u.tx == tx) else { return };
        for id in upgrade.stores.values().chain(&upgrade.made) {
            if !db.stores.values().any(|x| x == id) {
                self.stores.remove(id);
            }
        }
    }
    // …or aborted: the version, the store names and every store put back; a store it made gone; its connection's
    // version and names as they were.
    fn upgrade_aborted(&mut self, tx: u32) {
        let Some((key, conn)) = self.transactions.get(&tx).map(|t| (t.db.clone(), t.conn)) else { return };
        let Some(db) = self.databases.get_mut(&key) else { return };
        let Some(upgrade) = db.upgrade.take_if(|u| u.tx == tx) else { return };
        db.version = upgrade.version;
        db.stores = upgrade.stores;
        let names = db.stores.keys().cloned().collect();
        for id in upgrade.made {
            self.stores.remove(&id);
        }
        for (id, store) in upgrade.saved {
            self.stores.insert(id, store);
        }
        if let Some(c) = self.connections.get_mut(&conn) {
            c.version = upgrade.version;
            c.store_names = names;
        }
    }
    // The version a database's transactions committed: an upgrade still running set its own.
    fn committed_version(db: &Database) -> f64 {
        db.upgrade.as_ref().map_or(db.version, |u| u.version)
    }

    // ── Agents ──
    // An agent gone with its realm: its connections closed, its transactions aborted (what they wrote put back), its
    // requests out of their queues.
    fn drop_agent(&mut self, agent: u64) {
        // (…its requests out first, the first of a queue too: a connection of its closing must not go on with a request
        // of its own that waited on it)
        let keys: Vec<DbKey> = self.queues.keys().cloned().collect();
        for key in keys {
            let head_gone = self.queues[&key].front().is_some_and(|p| p.agent == agent);
            if let Some(queue) = self.queues.get_mut(&key) {
                let head = queue.pop_front();
                queue.retain(|p| p.agent != agent);
                if let Some(head) = head {
                    queue.push_front(head);
                }
            }
            if head_gone {
                self.finish(&key);
            }
        }
        let conns: Vec<u32> = self.connections.iter().filter(|(_, c)| c.agent == agent).map(|(id, _)| *id).collect();
        for conn in &conns {
            let txs: Vec<u32> = self.transactions.iter().filter(|(_, t)| t.conn == *conn).map(|(id, _)| *id).collect();
            for tx in txs {
                crate::idb::undo_transaction(self, tx);
                self.upgrade_aborted(tx);
                self.finished(tx);
            }
            if let Some(c) = self.connections.get_mut(conn) {
                c.close_pending = true;
            }
            self.closed(*conn);
            self.ack(*conn);
        }
        self.connections.retain(|_, c| c.agent != agent || !c.closed);
    }
    // A session's storage cleared: every database of its partition gone, its stores with it.
    fn clear(&mut self, partition: u64) {
        let gone: Vec<DbKey> = self.databases.keys().filter(|k| k.partition == partition).cloned().collect();
        for key in gone {
            if let Some(db) = self.databases.remove(&key) {
                for id in db.stores.values() {
                    self.stores.remove(id);
                }
                if let Some(u) = db.upgrade {
                    for id in u.saved.keys().chain(&u.made) {
                        self.stores.remove(id);
                    }
                }
            }
        }
        self.queues.retain(|k, _| k.partition != partition);
        self.transactions.retain(|_, t| t.db.partition != partition);
        // (…and the cursors of the transactions gone with it, which no `finished` will come for)
        let transactions = &self.transactions;
        self.cursors.retain(|_, c| transactions.contains_key(&c.tx));
        self.connections.retain(|_, c| c.db.partition != partition);
    }
}

fn conflicts(a: &Transaction, b: &Transaction) -> bool {
    (a.mode != READONLY || b.mode != READONLY) && a.scope.iter().any(|n| b.scope.contains(n))
}

// Agent `agent` gone (agents.rs): its requests out of their queues, its transactions aborted, its connections closed.
pub(crate) fn agent_gone(agent: u64) {
    lock().drop_agent(agent);
}

// ── For the host ─────────────────────────────────────────────────────────────────────────────────────────────────────
// A session's databases deleted (its storage cleared).
pub(crate) fn clear(partition: u64) {
    lock().clear(partition);
}

// The bytes a storage key's databases hold, their names' and their stores' (storage_manager.rs).
pub(crate) fn usage(partition: u64, storage: &str) -> usize {
    let reg = lock();
    let databases = reg.databases.iter().filter(|(key, _)| key.partition == partition && key.storage == storage);
    databases.map(|(key, db)| 2 * key.name.len() + db.stores.values().filter_map(|id| reg.stores.get(id)).map(Store::usage).sum::<usize>()).sum()
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "idbOpen", open);
    register(scope, ns, "idbDeleteDatabase", delete_database);
    register(scope, ns, "idbTurn", turn);
    register(scope, ns, "idbAck", ack);
    register(scope, ns, "idbDatabases", databases);
    register(scope, ns, "idbConnection", connection);
    register(scope, ns, "idbClose", close);
    register(scope, ns, "idbTransaction", transaction);
    register(scope, ns, "idbFinished", finished);
    register(scope, ns, "idbTxState", tx_state);
    register(scope, ns, "idbCheck", check_op);
    register(scope, ns, "idbTxEnter", tx_enter);
    register(scope, ns, "idbTxLeave", tx_leave);
    register(scope, ns, "idbTxRequest", tx_request);
    register(scope, ns, "idbTxTake", tx_take);
    register(scope, ns, "idbTxRequeue", tx_requeue);
    register(scope, ns, "idbTxSteps", tx_steps);
    register(scope, ns, "idbTxCommit", tx_commit);
    register(scope, ns, "idbTxArm", tx_arm);
    register(scope, ns, "idbTxComplete", tx_complete);
    register(scope, ns, "idbTxAbort", tx_abort);
    register(scope, ns, "idbUpgradeEnd", upgrade_end);
    register(scope, ns, "idbRequestDone", request_done);
    register(scope, ns, "idbTxStoreId", tx_store_id);
    register(scope, ns, "idbTxScope", tx_scope);
    register(scope, ns, "idbClosePending", close_pending);
    register(scope, ns, "idbStoreCreate", store_create);
    register(scope, ns, "idbStoreDelete", store_delete);
    register(scope, ns, "idbStoreRename", store_rename);
}

fn u32_arg(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>, i: i32) -> u32 {
    args.get(i).uint32_value(scope).unwrap_or(0)
}
fn string_arg(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>, i: i32) -> String {
    args.get(i).to_rust_string_lossy(scope)
}
fn db_key(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>, agent: u64) -> Option<DbKey> {
    let storage = string_arg(scope, args, 0);
    let name = name_arg(scope, args.get(1))?;
    let partition = crate::agents::partition(agent)?;
    Some(DbKey { partition, storage, name })
}
fn names_value<'s>(scope: &mut v8::PinScope<'s, '_>, names: &[Name]) -> v8::Local<'s, v8::Value> {
    let items: Vec<v8::Local<v8::Value>> = names.iter().map(|n| name_value(scope, n)).collect();
    v8::Array::new_with_elements(scope, &items).into()
}

// __dom.idbOpen(storageKey, name, version, request): an open request queued (`version` undefined: none asked).
fn open(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(agent) = agent_of(scope) else { return };
    let Some(key) = db_key(scope, &args, agent) else { return };
    let version = args.get(2);
    let version = (!version.is_undefined()).then(|| version.number_value(scope)).flatten();
    let request = u32_arg(scope, &args, 3);
    lock().enqueue(key, agent, request, Some(version));
}
// __dom.idbDeleteDatabase(storageKey, name, request): a delete request queued.
fn delete_database(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(agent) = agent_of(scope) else { return };
    let Some(key) = db_key(scope, &args, agent) else { return };
    let request = u32_arg(scope, &args, 2);
    lock().enqueue(key, agent, request, None);
}
// __dom.idbTurn(entry): a queued request's turn come (its `TURN` notice's task).
fn turn(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let entry = u32_arg(scope, &args, 0);
    lock().turn(entry);
}
// __dom.idbAck(connection): the `versionchange` told it fired.
fn ack(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let conn = u32_arg(scope, &args, 0);
    lock().ack(conn);
}
// __dom.idbDatabases(storageKey) -> [name, version, …]: the session's databases of the storage key, at the version their
// transactions committed (none at 0).
fn databases(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(agent) = agent_of(scope) else { return };
    let storage = string_arg(scope, &args, 0);
    let found: Vec<(Name, f64)> = {
        let reg = lock();
        let Some(partition) = crate::agents::partition(agent) else { return };
        let mut found: Vec<(Name, f64)> = reg
            .databases
            .iter()
            .filter(|(k, _)| k.partition == partition && k.storage == storage)
            .map(|(k, db)| (k.name.clone(), Registry::committed_version(db)))
            .filter(|(_, v)| *v > 0.0)
            .collect();
        found.sort_by(|a, b| a.0.cmp(&b.0));
        found
    };
    let mut items = Vec::with_capacity(found.len() * 2);
    for (name, version) in found {
        items.push(name_value(scope, &name));
        items.push(v8::Number::new(scope, version).into());
    }
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}
// __dom.idbConnection(connection) -> [name, version, store names]: what a connection says of its database.
fn connection(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let conn = u32_arg(scope, &args, 0);
    let found = lock().connections.get(&conn).map(|c| (c.db.name.clone(), c.version, c.store_names.clone()));
    let Some((name, version, names)) = found else { return };
    let items = [name_value(scope, &name), v8::Number::new(scope, version).into(), names_value(scope, &names)];
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}
// __dom.idbClose(connection): its close pending — closed once its transactions are done.
fn close(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let conn = u32_arg(scope, &args, 0);
    lock().close(conn);
}
// What `transaction()` refuses (IDB §4.4 `transaction()`), in the order its steps check: an upgrade transaction of the
// connection running, its close pending (both InvalidStateError), a store of the scope that is none of the database's
// (NotFoundError), an empty scope (InvalidAccessError), a mode neither readonly nor readwrite (TypeError).
const TX_UPGRADE_RUNNING: i32 = -1;
const TX_CLOSING: i32 = -2;
const TX_NO_STORE: i32 = -3;
const TX_EMPTY_SCOPE: i32 = -4;
const TX_BAD_MODE: i32 = -5;
const READWRITE: u32 = 1;

// __dom.idbTransaction(connection, scope, mode) -> a transaction's number (whether it started its lifecycle's): scheduled — `STARTED`
// told once it may run, where it may not at once — its scope the names given, once each, sorted; or what refuses it
// (`TX_*`, negative).
fn transaction(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let conn = u32_arg(scope, &args, 0);
    let mut names = Vec::new();
    if let Ok(list) = v8::Local::<v8::Array>::try_from(args.get(1)) {
        for i in 0..list.length() {
            if let Some(n) = list.get_index(scope, i).and_then(|v| name_arg(scope, v)) {
                names.push(n);
            }
        }
    }
    names.sort();
    names.dedup();
    let mode = u32_arg(scope, &args, 2);
    let mut reg = lock();
    if reg.transactions.values().any(|t| t.conn == conn && t.mode == VERSIONCHANGE && t.state != FINISHED) {
        return rv.set_int32(TX_UPGRADE_RUNNING);
    }
    let Some(c) = reg.connections.get(&conn) else { return rv.set_int32(TX_CLOSING) };
    if c.close_pending {
        return rv.set_int32(TX_CLOSING);
    }
    let key = c.db.clone();
    let Some(db) = reg.databases.get(&key) else { return rv.set_int32(TX_NO_STORE) };
    if names.iter().any(|n| !db.stores.contains_key(n)) {
        return rv.set_int32(TX_NO_STORE);
    }
    if names.is_empty() {
        return rv.set_int32(TX_EMPTY_SCOPE);
    }
    if mode != READONLY && mode != READWRITE {
        return rv.set_int32(TX_BAD_MODE);
    }
    let tx = reg.next_id();
    reg.transactions.insert(tx, Transaction::new(conn, key.clone(), names, mode, false));
    reg.databases.get_mut(&key).expect("looked up").transactions.push(tx);
    reg.schedule(&key, Some(tx));
    rv.set_uint32(tx);
}
// __dom.idbFinished(transaction): it finished.
fn finished(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let tx = u32_arg(scope, &args, 0);
    lock().finished(tx);
}
// __dom.idbTxState(tx, state?) -> its state (0 active, 1 inactive, 2 committing, 3 finished — finished where it is gone),
// set to `state` where one is given (a value cloned while it is inactive, then put back) — but a finished one, which
// nothing brings back (a getter the clone ran may have aborted it): what it was.
fn tx_state(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let tx = u32_arg(scope, &args, 0);
    let set = (!args.get(1).is_undefined()).then(|| u32_arg(scope, &args, 1));
    let mut reg = lock();
    let Some(t) = reg.transactions.get_mut(&tx) else { return rv.set_uint32(FINISHED) };
    let was = t.state;
    if let Some(state) = set.filter(|_| was != FINISHED) {
        t.state = state;
    }
    rv.set_uint32(was);
}
// What a method checks before it runs (`idbCheck`): its transaction an upgrade transaction, its store — its index and
// its store — not deleted, the transaction active, not finished, neither committing nor finished, not read-only.
#[derive(Clone, Copy, PartialEq)]
enum Check {
    Upgrade,
    Source,
    Active,
    Unfinished,
    Uncommitted,
    Writable,
}
use Check::*;
impl Check {
    fn holds(self, reg: &Registry, tx: u32, mode: u32, store: u32, index: u32) -> bool {
        let state = reg.transactions.get(&tx).map_or(FINISHED, |t| t.state);
        match self {
            Upgrade => mode == VERSIONCHANGE,
            Source if index != 0 => reg.index_live(store, index),
            Source => reg.store_live(store),
            Active => state == ACTIVE,
            Unfinished => state != FINISHED,
            Uncommitted => state < COMMITTING,
            Writable => mode != READONLY,
        }
    }
    // The exception it fails with.
    fn error(self) -> &'static str {
        match self {
            Active => "TransactionInactiveError",
            Writable => "ReadOnlyError",
            _ => "InvalidStateError",
        }
    }
}
// The methods, each with its checks in the order its steps list them.
const TRANSACTION_OBJECT_STORE: u32 = 0;
const TRANSACTION_ABORT: u32 = 1;
const CREATE_OBJECT_STORE: u32 = 2;
const DELETE_OBJECT_STORE: u32 = 3;
const READ: u32 = 4;
const WRITE: u32 = 5;
const RENAME_STORE: u32 = 6;
const GET_INDEX: u32 = 7;
const CREATE_INDEX: u32 = 8;
const DELETE_INDEX: u32 = 9;
const RENAME_INDEX: u32 = 10;
const CURSOR_ADVANCE: u32 = 11;
const CURSOR_CONTINUE: u32 = 12;
const CURSOR_CONTINUE_PRIMARY_KEY: u32 = 13;
const CURSOR_UPDATE: u32 = 14;
const CURSOR_DELETE: u32 = 15;
fn checks_of(method: u32) -> &'static [Check] {
    match method {
        TRANSACTION_OBJECT_STORE => &[Unfinished],
        TRANSACTION_ABORT => &[Uncommitted],
        CREATE_OBJECT_STORE | DELETE_OBJECT_STORE => &[Upgrade, Active],
        READ => &[Source, Active],
        WRITE => &[Source, Active, Writable],
        RENAME_STORE | CREATE_INDEX | DELETE_INDEX | RENAME_INDEX => &[Upgrade, Source, Active],
        GET_INDEX => &[Source, Unfinished],
        CURSOR_ADVANCE | CURSOR_CONTINUE | CURSOR_CONTINUE_PRIMARY_KEY => &[Active, Source],
        CURSOR_UPDATE | CURSOR_DELETE => &[Active, Writable, Source],
        _ => &[Source, Active],
    }
}
// The words `method`'s `failed` check is refused in, of a source that is an index (`of_index`) or not.
fn refusal_words(method: u32, failed: Check, of_index: bool) -> String {
    let (interface, member) = match method {
        CREATE_OBJECT_STORE => ("IDBDatabase", "createObjectStore"),
        DELETE_OBJECT_STORE => ("IDBDatabase", "deleteObjectStore"),
        CURSOR_ADVANCE => ("IDBCursor", "advance"),
        CURSOR_CONTINUE => ("IDBCursor", "continue"),
        CURSOR_CONTINUE_PRIMARY_KEY => ("IDBCursor", "continuePrimaryKey"),
        CURSOR_UPDATE => ("IDBCursor", "update"),
        CURSOR_DELETE => ("IDBCursor", "delete"),
        _ => ("", ""),
    };
    let words = match (failed, method) {
        (Upgrade, CREATE_OBJECT_STORE | DELETE_OBJECT_STORE) => "The database is not running a version change transaction.",
        (Upgrade, RENAME_STORE) => "The object store can only be renamed in a version change transaction.",
        (Upgrade, CREATE_INDEX) => "Indexes can only be created in a version change transaction.",
        (Upgrade, DELETE_INDEX) => "Indexes can only be deleted in a version change transaction.",
        (Upgrade, _) => "The index can only be renamed in a version change transaction.",
        (Source, _) if interface == "IDBCursor" => "The cursor's source or effective object store has been deleted.",
        (Source, _) if of_index => "The index or its object store has been deleted.",
        (Source, _) => "The object store has been deleted.",
        (Active, _) => "The transaction is not active.",
        (Unfinished | Uncommitted, _) => "The transaction has finished.",
        (Writable, CURSOR_UPDATE) => "The record may not be updated inside a read-only transaction.",
        (Writable, CURSOR_DELETE) => "The record may not be deleted inside a read-only transaction.",
        (Writable, _) => "The transaction is read-only.",
    };
    if member.is_empty() { words.to_owned() } else { format!("Failed to execute '{member}' on '{interface}': {words}") }
}
// __dom.idbCheck(method, tx, mode, store, index): what `method` (`READ` …) checks before it runs, the first that fails
// thrown. A transaction gone is a finished one, its mode the one it was made with; no index 0.
fn check_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let [method, tx, mode, store, index] = [0, 1, 2, 3, 4].map(|i| u32_arg(scope, &args, i));
    let failed = {
        let reg = lock();
        checks_of(method).iter().copied().find(|check| !check.holds(&reg, tx, mode, store, index))
    };
    if let Some(failed) = failed {
        crate::clone::throw_named(scope, failed.error(), &refusal_words(method, failed, index != 0));
    }
}
// __dom.idbTxEnter(tx): active while a request's event's listeners run, where it was inactive.
fn tx_enter(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let tx = u32_arg(scope, &args, 0);
    if let Some(t) = lock().transactions.get_mut(&tx).filter(|t| t.state == INACTIVE) {
        t.state = ACTIVE;
    }
}
// What a transaction's leaving the listeners of an event fired at its request leaves to do (`idbTxLeave`): nothing, a
// listener having committed or aborted it (`SETTLED`); nothing more than its being inactive again (`LEFT`); or, where it
// was still active after them, abort it — with an AbortError, a listener having thrown ("fire a success event", "fire an
// error event", an upgrade's `upgradeneeded`), or with the request's error, an error event no listener canceled.
const SETTLED: u32 = 0;
const LEFT: u32 = 1;
const ABORT_THREW: u32 = 2;
const ABORT_FAILED: u32 = 3;
// __dom.idbTxLeave(tx, listenersThrew, errorNotCanceled) -> what is left to do (`SETTLED` / `LEFT` / `ABORT_*`): inactive
// again, where it was still active — also as its creating task's microtasks have run (HTML "cleanup Indexed Database
// transactions"), no listener of the kind.
fn tx_leave(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let tx = u32_arg(scope, &args, 0);
    let (threw, not_canceled) = (args.get(1).is_true(), args.get(2).is_true());
    let mut reg = lock();
    let active = reg.transactions.get_mut(&tx).filter(|t| t.state == ACTIVE).map(|t| t.state = INACTIVE).is_some();
    rv.set_uint32(match (active, threw, not_canceled) {
        (false, ..) => SETTLED,
        (true, true, _) => ABORT_THREW,
        (true, false, true) => ABORT_FAILED,
        (true, false, false) => LEFT,
    });
}
// __dom.idbTxRequest(tx, request) -> `steps`: a request (the agent's number for it) to run after every earlier one.
fn tx_request(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (tx, request) = (u32_arg(scope, &args, 0), u32_arg(scope, &args, 1));
    let mut reg = lock();
    if let Some(t) = reg.transactions.get_mut(&tx) {
        t.requests.push_back(request);
    }
    rv.set_uint32(reg.steps(tx));
}
// __dom.idbTxTake(tx) -> the request its run task runs, or -1 (none: an abort finished it meanwhile).
fn tx_take(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let tx = u32_arg(scope, &args, 0);
    let mut reg = lock();
    let Some(t) = reg.transactions.get_mut(&tx) else { return rv.set_int32(-1) };
    t.running = false;
    let next = if t.state == FINISHED { None } else { t.requests.pop_front() };
    rv.set_int32(next.map_or(-1, |r| r as i32));
}
// __dom.idbTxRequeue(tx, request): a request taken back to the front (one failing in a committing transaction, which
// aborts it — the request still unprocessed).
fn tx_requeue(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let (tx, request) = (u32_arg(scope, &args, 0), u32_arg(scope, &args, 1));
    if let Some(t) = lock().transactions.get_mut(&tx) {
        t.requests.push_front(request);
    }
}
// __dom.idbTxSteps(tx) -> `steps`, once something moved (it started, a request was processed, it went inactive).
fn tx_steps(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let tx = u32_arg(scope, &args, 0);
    rv.set_uint32(lock().steps(tx));
}
// __dom.idbTxCommit(tx) -> `steps`: "commit a transaction" — committing at once.
fn tx_commit(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let tx = u32_arg(scope, &args, 0);
    let mut reg = lock();
    if let Some(t) = reg.transactions.get_mut(&tx) {
        t.state = COMMITTING;
    }
    rv.set_uint32(reg.steps(tx));
}
// __dom.idbTxArm(tx): an upgrade transaction's `upgradeneeded` dispatched — it may commit by itself from now.
fn tx_arm(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let tx = u32_arg(scope, &args, 0);
    if let Some(t) = lock().transactions.get_mut(&tx) {
        t.armed = true;
    }
}
// __dom.idbTxComplete(tx) -> whether its commit finishes now (its `complete` to fire): finished where it was still
// committing, what it wrote kept.
fn tx_complete(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let tx = u32_arg(scope, &args, 0);
    let mut reg = lock();
    let Some(t) = reg.transactions.get_mut(&tx).filter(|t| t.state == COMMITTING) else { return rv.set_bool(false) };
    t.state = FINISHED;
    crate::idb::keep_transaction(&mut reg, tx);
    rv.set_bool(true);
}
// __dom.idbTxAbort(tx) -> the requests it had waiting, to fail, or null where it had finished (`abort`).
fn tx_abort(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let tx = u32_arg(scope, &args, 0);
    let Some(unprocessed) = lock().abort(tx) else { return rv.set_null() };
    let items: Vec<f64> = unprocessed.into_iter().map(f64::from).collect();
    rv.set(crate::dom::f64_array(scope, &items).into());
}
// __dom.idbUpgradeEnd(transaction, aborted): an upgrade transaction committed or aborted — what it began from let go, or
// put back.
fn upgrade_end(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let tx = u32_arg(scope, &args, 0);
    let aborted = args.get(1).is_true();
    let mut reg = lock();
    if aborted {
        reg.upgrade_aborted(tx);
    } else {
        reg.upgrade_committed(tx);
    }
}

// __dom.idbRequestDone(request): an open request answered once its upgrade finished — the next request's turn.
fn request_done(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(agent) = agent_of(scope) else { return };
    let request = u32_arg(scope, &args, 0);
    let mut reg = lock();
    let key = reg.queues.iter().find(|(_, q)| q.front().is_some_and(|p| p.agent == agent && p.request == request)).map(|(k, _)| k.clone());
    if let Some(key) = key {
        reg.finish(&key);
    }
}

// ── The schema ──
// __dom.idbTxStoreId(transaction, name) -> the number of the store `name` its `objectStore()` gives — one of its scope's,
// or any of an upgrade's database — or 0 for none.
fn tx_store_id(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let tx = u32_arg(scope, &args, 0);
    let Some(name) = name_arg(scope, args.get(1)) else { return rv.set_uint32(0) };
    let reg = lock();
    let id = reg
        .transactions
        .get(&tx)
        .filter(|t| t.mode == VERSIONCHANGE || t.scope.contains(&name))
        .and_then(|t| reg.databases.get(&t.db))
        .and_then(|db| db.stores.get(&name).copied());
    rv.set_uint32(id.unwrap_or(0));
}
// __dom.idbTxScope(transaction) -> its scope: the names of its stores, sorted.
fn tx_scope(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let tx = u32_arg(scope, &args, 0);
    let names = lock().transactions.get(&tx).map_or_else(Vec::new, |t| t.scope.clone());
    let values: Vec<v8::Local<v8::Value>> = names.iter().map(|n| name_value(scope, n)).collect();
    rv.set(v8::Array::new_with_elements(scope, &values).into());
}
// __dom.idbClosePending(connection) -> whether its close is pending (or it is closed).
fn close_pending(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let conn = u32_arg(scope, &args, 0);
    rv.set_bool(lock().connections.get(&conn).is_none_or(|c| c.close_pending || c.closed));
}
// What `createObjectStore()` refuses (§4.4), in the order its steps check: a key path that is not valid (SyntaxError), a
// store of the name (ConstraintError), a key generator with an empty or a list key path (InvalidAccessError).
const STORE_BAD_KEY_PATH: i32 = -1;
const STORE_EXISTS: i32 = -2;
const STORE_AUTO_INCREMENT_PATH: i32 = -3;

// __dom.idbStoreCreate(transaction, name, keyPath, autoIncrement) -> a new store's number, in the upgrade's database, or
// what refuses it (`STORE_*`, negative).
fn store_create(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let tx = u32_arg(scope, &args, 0);
    let Some(name) = name_arg(scope, args.get(1)) else { return rv.set_int32(STORE_EXISTS) };
    let key_path = crate::idb::key_path_arg(scope, args.get(2));
    let auto_increment = args.get(3).is_true();
    if key_path != KeyPath::None && !key_path.is_valid() {
        return rv.set_int32(STORE_BAD_KEY_PATH);
    }
    let mut reg = lock();
    let Some((key, conn)) = reg.transactions.get(&tx).map(|t| (t.db.clone(), t.conn)) else { return rv.set_int32(STORE_EXISTS) };
    if reg.databases.get(&key).is_none_or(|db| db.stores.contains_key(&name)) {
        return rv.set_int32(STORE_EXISTS);
    }
    // (…a key generator's key put where the key path points: an empty one points nowhere, a list at no one place)
    let points_nowhere = match &key_path {
        KeyPath::Path(path) => path.is_empty(),
        KeyPath::List(_) => true,
        KeyPath::None => false,
    };
    if auto_increment && points_nowhere {
        return rv.set_int32(STORE_AUTO_INCREMENT_PATH);
    }
    let id = reg.next_id();
    reg.stores.insert(id, Store::new(key.clone(), name.clone(), key_path, auto_increment));
    let db = reg.databases.get_mut(&key).expect("looked up");
    db.stores.insert(name, id);
    if let Some(upgrade) = &mut db.upgrade {
        upgrade.made.push(id);
    }
    let names = db.stores.keys().cloned().collect();
    if let Some(c) = reg.connections.get_mut(&conn) {
        c.store_names = names;
    }
    rv.set_uint32(id);
}
// __dom.idbStoreDelete(transaction, name) -> the number of the store deleted from the upgrade's database, or 0 for none.
fn store_delete(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let tx = u32_arg(scope, &args, 0);
    let Some(name) = name_arg(scope, args.get(1)) else { return rv.set_uint32(0) };
    let mut reg = lock();
    let Some((key, conn)) = reg.transactions.get(&tx).map(|t| (t.db.clone(), t.conn)) else { return rv.set_uint32(0) };
    let Some(db) = reg.databases.get_mut(&key) else { return rv.set_uint32(0) };
    let Some(id) = db.stores.remove(&name) else { return rv.set_uint32(0) };
    let names = db.stores.keys().cloned().collect();
    // (…its records kept, for the requests queued before the deletion and for an abort, until the upgrade ends)
    if let Some(c) = reg.connections.get_mut(&conn) {
        c.store_names = names;
    }
    rv.set_uint32(id);
}
// __dom.idbStoreRename(transaction, store, name) -> whether it took the name (none of the database's other stores has it).
fn store_rename(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (tx, store) = (u32_arg(scope, &args, 0), u32_arg(scope, &args, 1));
    let Some(name) = name_arg(scope, args.get(2)) else { return rv.set_bool(false) };
    let mut reg = lock();
    let Some((key, conn)) = reg.transactions.get(&tx).map(|t| (t.db.clone(), t.conn)) else { return rv.set_bool(false) };
    let Some(old) = reg.stores.get(&store).map(|st| st.name.clone()) else { return rv.set_bool(false) };
    if old == name {
        return rv.set_bool(true);
    }
    let Some(db) = reg.databases.get_mut(&key) else { return rv.set_bool(false) };
    if db.stores.contains_key(&name) {
        return rv.set_bool(false);
    }
    db.stores.remove(&old);
    db.stores.insert(name.clone(), store);
    let names = db.stores.keys().cloned().collect();
    if let Some(c) = reg.connections.get_mut(&conn) {
        c.store_names = names;
    }
    if let Some(st) = reg.stores.get_mut(&store) {
        st.name = name;
    }
    rv.set_bool(true);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(s: &str) -> Name {
        s.encode_utf16().collect()
    }
    fn key(s: &str) -> DbKey {
        DbKey { partition: 1, storage: "o".into(), name: name(s) }
    }
    fn agent() -> u64 {
        crate::agents::new_agent(1, 0)
    }
    fn taken(agent: u64) -> Vec<(u32, [f64; 4])> {
        crate::agents::take(agent).into_iter().map(|n| (n.kind, n.args)).collect()
    }

    // An open of a new database: its turn a task later, an upgrade begun, the version committed only as it commits.
    #[test]
    fn an_open_upgrades_a_new_database() {
        let mut reg = Registry::default();
        let a = agent();
        reg.enqueue(key("db"), a, 7, Some(None));
        let turn = taken(a);
        assert_eq!(turn[0].0, TURN);
        reg.turn(turn[0].1[0] as u32);
        let n = taken(a);
        assert_eq!(n.len(), 1);
        assert_eq!((n[0].0, n[0].1[0], n[0].1[3]), (UPGRADE, 7.0, 0.0));
        let tx = n[0].1[2] as u32;
        assert_eq!(Registry::committed_version(&reg.databases[&key("db")]), 0.0);
        reg.upgrade_committed(tx);
        assert_eq!(Registry::committed_version(&reg.databases[&key("db")]), 1.0);
    }

    // A second agent's open of a newer version: `versionchange` at the first's connection, `blocked` while it stays
    // open, the upgrade once it closes.
    #[test]
    fn an_upgrade_waits_for_another_agents_connection() {
        let mut reg = Registry::default();
        let (a, b) = (agent(), agent());
        reg.enqueue(key("db"), a, 1, Some(Some(1.0)));
        let t = taken(a)[0].1[0] as u32;
        reg.turn(t);
        let up = taken(a)[0].1;
        reg.finished(up[2] as u32);
        reg.upgrade_committed(up[2] as u32);
        reg.finish(&key("db"));
        let conn_a = up[1] as u32;
        reg.enqueue(key("db"), b, 2, Some(Some(2.0)));
        let t = taken(b)[0].1[0] as u32;
        reg.turn(t);
        let to_a = taken(a);
        assert_eq!(to_a, vec![(VERSION_CHANGE, [f64::from(conn_a), 1.0, 2.0, 0.0])]);
        assert!(taken(b).is_empty());
        reg.ack(conn_a);
        assert_eq!(taken(b), vec![(BLOCKED, [2.0, 1.0, 2.0, 0.0])]);
        reg.close(conn_a);
        let n = taken(b);
        assert_eq!((n[0].0, n[0].1[3]), (UPGRADE, 1.0));
    }

    // Transactions overlapping where either writes run one after the other; read-only ones at once.
    #[test]
    fn transactions_start_as_they_may() {
        let mut reg = Registry::default();
        let a = agent();
        reg.databases.insert(key("db"), Database { version: 1.0, stores: BTreeMap::from([(name("s"), 9)]), connections: vec![1], transactions: Vec::new(), upgrade: None });
        reg.connections.insert(1, Connection { db: key("db"), agent: a, version: 1.0, store_names: vec![name("s")], close_pending: false, closed: false });
        let new_tx = |reg: &mut Registry, id: u32, mode: u32| {
            reg.transactions.insert(id, Transaction::new(1, key("db"), vec![name("s")], mode, false));
            reg.databases.get_mut(&key("db")).expect("made").transactions.push(id);
            reg.schedule(&key("db"), None);
        };
        new_tx(&mut reg, 10, 1);
        new_tx(&mut reg, 11, READONLY);
        new_tx(&mut reg, 12, READONLY);
        assert_eq!(taken(a), vec![(STARTED, [10.0, 0.0, 0.0, 0.0])]);
        reg.finished(10);
        assert_eq!(taken(a), vec![(STARTED, [11.0, 0.0, 0.0, 0.0]), (STARTED, [12.0, 0.0, 0.0, 0.0])]);
    }
}
