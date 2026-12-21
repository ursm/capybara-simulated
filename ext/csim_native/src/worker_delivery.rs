// What a window's host does with what its workers posted it (browser.rb `deliver_worker_messages`), the engine's:
//
// - the ORDER a delivery takes a drain of the outbox in — by kind, a fixed order, each kind's in the order the workers
//   posted them: what changes routing first (a port's end taken or given up, so a port message in the same drain routes;
//   a client navigation only queued), then what changes a client's control (a claim, a lifecycle phase — held for the
//   window's next step), the lifecycle's wakeups, and then what reaches script: port messages — and the ports closed
//   after them, as a message posted before its port's `close()` is delivered all the same — client messages, fetch
//   answers, stream frames, the replies that let go of what was owed, and the messages to the workers' owners;
// - which of those messages to a client come causally AFTER a claim — posted behind one in the outbox, or behind one held
//   from an earlier drain: `clients.claim()` sets each client's active worker before its promise resolves, so a message
//   sent after `await clients.claim()` finds its client controlled — the claims taken effect before it is delivered;
// - the controller changes held for the window's next step (a claim, a phase), in the order the workers made them, which
//   a step boundary of the window's event loop applies (V8Runtime#run_loop_step) — never a read or a command of the host's
//   that merely drained the outbox: a worker runs on its own thread, so when its claim reaches the outbox is a matter of
//   real time, not of the window's.

use std::collections::VecDeque;
use std::sync::{MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use magnus::{prelude::*, r_hash::ForEach, RArray, RHash, RString, Symbol, Value};

use crate::worker_host::{WorkerHost, BROADCAST, FETCH, MESSAGE, POSTED};

// A delivery's stages, in its order: the posts of some kinds (each kind's in the order posted, its own command), or a
// command of the host's made of the drain. What changes routing comes first — a port's end taken or given up, so a port
// message in the same drain routes; a client navigation only queued — then what changes a client's control and the
// lifecycle's wakeups, and then what reaches script: port messages and then the ends closed (HTML: a message posted
// before `close()` is in its target's queue already — Chrome 159 and Firefox 162 deliver it; a closed port posts no
// more, so none in the drain comes after its close), client messages, fetch answers, stream frames, the replies that let
// go of what was owed, and the messages to the workers' owners.
enum Stage {
    Posts(&'static [&'static str]),
    // the jobs the workers left, run (browser.rb `run_sw_job_events`): one a worker made while evaluating queues behind
    // its own Register job, and its script's outcome makes it its registration's installing worker — before a
    // `skipWaiting()` of its install phase in the same drain is taken
    RunJobs,
    // the claims and phases, held for the window's next step (`changes_hold`) — the phases applied at once where nothing
    // is held — as the host reaches them: after the jobs run, which may have taken what was held; and what is held then
    // is what a port or client message after them waits on
    Hold,
    // Try Activate, once however many asked
    TryActivate,
    // what the answers delivered let go of
    Released,
    // the messages to the workers' owners: a nested worker's to its parent worker, the rest to the window
    Owner,
}
const STAGES: &[Stage] = &[
    Stage::Posts(&["broadcast"]),
    Stage::Posts(&["port_here", "port_gone", "port_redeliver"]),
    Stage::Posts(&["sw_client_navigate"]),
    Stage::RunJobs,
    Stage::Hold,
    Stage::Posts(&["sw_reaped"]),
    Stage::Posts(&["sw_skip_waiting"]),
    Stage::TryActivate,
    Stage::Posts(&[PORT_MESSAGE]),
    Stage::Posts(&["port_closed"]),
    Stage::Posts(&[CLIENT_MESSAGE]),
    Stage::Posts(&["ports_forget"]),
    Stage::Posts(&[FETCH_RESPONSE]),
    Stage::Posts(&["fr_start", "fr_chunk", "fr_close", "fr_error"]),
    Stage::Released,
    Stage::Owner,
];
const PORT_MESSAGE: &str = "port_msg";
const FETCH_RESPONSE: &str = "fetch_response";
const STREAM_ENDS: [&str; 2] = ["fr_close", "fr_error"];
const CLAIM: &str = "sw_claim";
const PHASE: &str = "sw_phase";
const TRY_ACTIVATE: &str = "sw_try_activate";
// (…a reply that lets go of a message to a service worker, of a broadcast)
const SWACK: &str = "swack";
const BCACK: &str = "bcack";
// (…a post that only wakes the window, whose job queue the host took before)
const SKIPPED: &str = "sw_job_event";
// (…a worker's script fetch's timing, a message to its owner that answers none of the owner's posts)
const TIMING: &str = "__timing";

// What a delivery does, a step of its plan: a post — by its index in the drain — delivered as the command its kind
// names, and for a port or client message whether the controller changes held take effect before it; or one of the
// host's.
#[derive(Debug, PartialEq)]
pub(crate) enum Step {
    Post(usize, bool),
    RunJobs,
    // the claims and the phases, by index (none: what is held sampled all the same)
    Hold(Vec<usize>, Vec<usize>),
    TryActivate,
    // the fetches answered (a fetch response, a stream's last frame), the broadcasts and service-worker messages
    // acknowledged, and the owners' messages that are replies, by index
    Released(usize, usize, usize, Vec<usize>),
    Owner(Vec<usize>),
}

// The plan of a delivery of a drain whose kinds are `kinds` (in the order posted). A port or client message comes
// causally AFTER a claim posted before it in the drain, or held from an earlier one (the host's to tell as it reaches the
// drain's `Hold`): `clients.claim()` sets each client's active worker before its promise resolves, so a message sent after
// `await clients.claim()` finds its client controlled — the claims take effect before it is delivered.
pub(crate) fn delivery_plan(kinds: &[String]) -> Vec<Step> {
    let first_claim = kinds.iter().position(|k| k == CLAIM);
    let of = |names: &[&str]| kinds.iter().enumerate().filter(|(_, k)| names.contains(&k.as_str())).map(|(i, _)| i).collect::<Vec<_>>();
    let count = |names: &[&str]| kinds.iter().filter(|k| names.contains(&k.as_str())).count();
    let commands = |k: &str| STAGES.iter().any(|stage| matches!(stage, Stage::Posts(names) if names.contains(&k)));
    let owners: Vec<usize> = kinds.iter().enumerate().filter(|(_, k)| !commands(k) && ![CLAIM, PHASE, TRY_ACTIVATE, SWACK, BCACK, SKIPPED].contains(&k.as_str())).map(|(i, _)| i).collect();
    if owners.is_empty() && kinds.iter().all(|k| k == SKIPPED) {
        return Vec::new();
    }
    let mut plan = Vec::new();
    for stage in STAGES {
        match stage {
            Stage::Posts(names) => {
                let after_claims = names.contains(&PORT_MESSAGE) || names.contains(&CLIENT_MESSAGE);
                plan.extend(of(names).into_iter().map(|i| Step::Post(i, after_claims && first_claim.is_some_and(|c| i > c))));
            }
            Stage::RunJobs => plan.push(Step::RunJobs),
            Stage::Hold => {
                let (claims, phases) = (of(&[CLAIM]), of(&[PHASE]));
                if !(claims.is_empty() && phases.is_empty() && count(&[PORT_MESSAGE, CLIENT_MESSAGE]) == 0) {
                    plan.push(Step::Hold(claims, phases));
                }
            }
            Stage::TryActivate => {
                if count(&[TRY_ACTIVATE]) > 0 {
                    plan.push(Step::TryActivate);
                }
            }
            Stage::Released => {
                let replies: Vec<usize> = owners.iter().copied().filter(|&i| kinds[i] != TIMING).collect();
                let (fetches, broadcasts, messages) = (count(&[FETCH_RESPONSE]) + count(&STREAM_ENDS), count(&[BCACK]), count(&[SWACK]));
                if fetches + broadcasts + messages > 0 || !replies.is_empty() {
                    plan.push(Step::Released(fetches, broadcasts, messages, replies));
                }
            }
            Stage::Owner => {
                if !owners.is_empty() {
                    plan.push(Step::Owner(owners.clone()));
                }
            }
        }
    }
    plan
}

// ── The outbox ──
// What the workers post their window's host — from their own threads, any time — kept as plain data until the window's
// thread takes a drain of it (`outbox_take`): each its kind and its fields as the poster gave them, a hash of symbols to
// strings, numbers, booleans, lists and hashes, nothing of Ruby's kept (no object a GC could move or free).
#[derive(Clone, PartialEq)]
pub(crate) enum Datum {
    Nil,
    Bool(bool),
    Int(i64),
    Float(f64),
    // a string, and its encoding (an index, the process's)
    Str(Vec<u8>, magnus::encoding::Index),
    Sym(String),
    List(Vec<Datum>),
    Map(Vec<(Datum, Datum)>),
}

impl Datum {
    fn read(ruby: &magnus::Ruby, v: Value) -> Result<Datum, magnus::Error> {
        if v.is_nil() {
            return Ok(Datum::Nil);
        }
        if v.is_kind_of(ruby.class_true_class()) {
            return Ok(Datum::Bool(true));
        }
        if v.is_kind_of(ruby.class_false_class()) {
            return Ok(Datum::Bool(false));
        }
        if let Some(s) = RString::from_value(v) {
            return Ok(Datum::Str(crate::fetch_rules::ruby_bytes(s), s.enc_get()));
        }
        if let Some(sym) = Symbol::from_value(v) {
            return Ok(Datum::Sym(sym.name()?.into_owned()));
        }
        if v.is_kind_of(ruby.class_integer()) {
            // (…one past 64 bits no post carries: the posting code's bug, as below)
            return magnus::TryConvert::try_convert(v).map(Datum::Int).map_err(|_| magnus::Error::new(ruby.exception_arg_error(), "a worker's post can't carry an Integer past 64 bits"));
        }
        if v.is_kind_of(ruby.class_float()) {
            return Ok(Datum::Float(magnus::TryConvert::try_convert(v)?));
        }
        if let Some(a) = RArray::from_value(v) {
            return Ok(Datum::List(a.into_iter().map(|e| Datum::read(ruby, e)).collect::<Result<_, _>>()?));
        }
        if let Some(h) = RHash::from_value(v) {
            let mut pairs = Vec::new();
            h.foreach(|k: Value, e: Value| {
                pairs.push((Datum::read(ruby, k)?, Datum::read(ruby, e)?));
                Ok(ForEach::Continue)
            })?;
            return Ok(Datum::Map(pairs));
        }
        // (…what a post may carry is plain data; anything else is the posting code's bug, raised where it posts — the post
        // made none of)
        Err(magnus::Error::new(ruby.exception_arg_error(), format!("a worker's post can't carry a {}", unsafe { v.classname() })))
    }
    fn write(&self, ruby: &magnus::Ruby) -> Value {
        match self {
            Datum::Nil => ruby.qnil().as_value(),
            Datum::Bool(b) => if *b { ruby.qtrue().as_value() } else { ruby.qfalse().as_value() },
            Datum::Int(i) => ruby.integer_from_i64(*i).as_value(),
            Datum::Float(f) => ruby.float_from_f64(*f).as_value(),
            Datum::Str(bytes, encoding) => ruby.enc_str_new(bytes, *encoding).as_value(),
            Datum::Sym(name) => ruby.to_symbol(name).as_value(),
            Datum::List(items) => {
                let a = ruby.ary_new_capa(items.len());
                for item in items {
                    let _ = a.push(item.write(ruby));
                }
                a.as_value()
            }
            Datum::Map(pairs) => {
                let h = ruby.hash_new();
                for (k, v) in pairs {
                    let _ = h.aset(k.write(ruby), v.write(ruby));
                }
                h.as_value()
            }
        }
    }
    // …its field `name`, nil for none.
    fn field(&self, name: &str) -> Option<&Datum> {
        let Datum::Map(pairs) = self else { return None };
        pairs.iter().find(|(k, _)| matches!(k, Datum::Sym(s) if s == name)).map(|(_, v)| v)
    }
    // …as an integer (0 for none: a handle's is never that).
    fn int(&self, name: &str) -> i64 {
        match self.field(name) {
            Some(Datum::Int(i)) => *i,
            Some(Datum::Str(bytes, _)) => std::str::from_utf8(bytes).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0),
            _ => 0,
        }
    }
    // A posted hash's `:kind`, as a string.
    fn kind(&self) -> String {
        self.text("kind")
    }
    // …its field `name`, as a string ('' for none).
    fn text(&self, name: &str) -> String {
        match self.field(name) {
            Some(Datum::Str(bytes, _)) => String::from_utf8_lossy(bytes).into_owned(),
            Some(Datum::Sym(s)) => s.clone(),
            _ => String::new(),
        }
    }
}

#[derive(Default)]
pub(crate) struct Outbox {
    posted: VecDeque<(String, Datum)>,
    // A service worker's messages to a navigation's reserved client — its document not committed yet, which a deadlocked
    // worker's `Clients.get` resolved to early (workers.js `swBreakSelfWait`) — held, by the client's id, until it is a
    // client or none (`outbox_release`): HTML's client message queue, enabled once the client is execution ready.
    held_for_clients: Vec<(String, (String, Datum))>,
}

// The kind of a service worker's message to a client, and its field naming the client.
const CLIENT_MESSAGE: &str = "sw_client_msg";
const CLIENT: &str = "client";
const HANDLE: &str = "handle";

// How many posts there are, and whether any controller change is held — read with no lock by the window's checks every
// step (`outbox_empty?`, `changes_held?`), written under their locks.
#[derive(Default)]
pub(crate) struct Counts {
    posts: std::sync::atomic::AtomicUsize,
    held: std::sync::atomic::AtomicBool,
}

impl WorkerHost {
    fn outbox(&self) -> MutexGuard<'_, Outbox> {
        self.outbox.lock().unwrap_or_else(PoisonError::into_inner)
    }
    // #outbox_post(hash) — a worker's post, from any thread: the window's thread woken where it waits for one.
    fn outbox_post(ruby: &magnus::Ruby, rb_self: &Self, hash: RHash) -> Result<(), magnus::Error> {
        let datum = Datum::read(ruby, hash.as_value())?;
        let kind = datum.kind();
        let mut outbox = rb_self.outbox();
        outbox.posted.push_back((kind, datum));
        rb_self.counts.posts.store(outbox.posted.len(), std::sync::atomic::Ordering::Release);
        drop(outbox);
        rb_self.outbox_posted.notify_all();
        Ok(())
    }
    // #outbox_empty? -> whether nothing is posted.
    fn outbox_empty(&self) -> bool {
        self.counts.posts.load(std::sync::atomic::Ordering::Acquire) == 0
    }
    // #outbox_clear — every post let go of, those held for a client too: the session's reset.
    fn outbox_clear(&self) {
        let mut outbox = self.outbox();
        outbox.posted.clear();
        outbox.held_for_clients.clear();
        self.counts.posts.store(0, std::sync::atomic::Ordering::Release);
    }
    // #outbox_release(client) — what was held for client `client` posted again, as it settled (to a client its next
    // delivery routes to, or to none, whose messages it drops).
    fn outbox_release(&self, client: String) {
        let mut outbox = self.outbox();
        let (released, held): (Vec<_>, Vec<_>) = std::mem::take(&mut outbox.held_for_clients).into_iter().partition(|(id, _)| *id == client);
        outbox.held_for_clients = held;
        if released.is_empty() {
            return;
        }
        outbox.posted.extend(released.into_iter().map(|(_, post)| post));
        self.counts.posts.store(outbox.posted.len(), std::sync::atomic::Ordering::Release);
        drop(outbox);
        self.outbox_posted.notify_all();
    }
    // #outbox_wait(seconds) -> whether something is posted, waiting for it at most `seconds` with the GVL released (an
    // interrupt of the thread ending the wait at once).
    fn outbox_wait(&self, seconds: f64) -> Result<bool, magnus::Error> {
        if !self.outbox_empty() {
            return Ok(true);
        }
        let deadline = Instant::now() + Duration::from_secs_f64(seconds.max(0.0));
        let cancel = std::sync::atomic::AtomicBool::new(false);
        crate::gvl::without_gvl_interruptibly(&|| self.interrupted(&cancel), || {
            let mut outbox = self.outbox();
            loop {
                if !outbox.posted.is_empty() {
                    return true;
                }
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() || cancel.load(std::sync::atomic::Ordering::Acquire) {
                    return false;
                }
                outbox = self.outbox_posted.wait_timeout(outbox, left).unwrap_or_else(PoisonError::into_inner).0;
            }
        })
    }
    // #outbox_take(partition) -> `[taken, commands]`: how many posts a drain of the outbox took, and what the window's host
    // does with them, in order (`delivery_plan`) — each `[verb, …]`:
    //
    // - `[kind, post, after_claim]` a post, delivered as its kind says; `after_claim` — a port or client message — whether
    //   a claim of the drain came before it, so the controller changes held take effect before it, as they do where any
    //   was held as the host reached `:hold`
    // - `[:run_jobs]` the jobs the workers left, run
    // - `[:hold, claims, phases]` the drain's claims (workers) and lifecycle phases (`[worker, phase, ok]` each), held
    //   for the window's next step where the host has any held then — after the jobs ran — or the drain has a claim, else
    //   its phases taken effect at once (`changes_hold`)
    // - `[:try_activate]` Try Activate
    // - `[:released, [fetches, broadcasts, messages, repliers]]` what the answers delivered let go of
    //   (`drain_released`)
    // - `[:to_parent, worker, posts]` a nested worker's messages to its parent worker, whose Worker objects they are
    // - `[:to_owner, posts]` the rest of the messages to the workers' owners, the window's
    //
    // A message to a reserved client of service worker partition `partition` (sw_registry.rs) is held for it instead
    // (`held_for_clients`).
    fn outbox_take(ruby: &magnus::Ruby, rb_self: &Self, partition: u64) -> (usize, RArray) {
        let posted: Vec<(String, Datum)> = {
            let mut outbox = rb_self.outbox();
            rb_self.counts.posts.store(0, std::sync::atomic::Ordering::Release);
            outbox.posted.drain(..).collect()
        };
        // (…the registry asked with the outbox let go of: no lock of the two held across the other)
        let mut drained = Vec::with_capacity(posted.len());
        let mut held = Vec::new();
        for (kind, post) in posted {
            let client = if kind == CLIENT_MESSAGE { post.text(CLIENT) } else { String::new() };
            if !client.is_empty() && crate::sw_registry::client_reserved(partition, &client) {
                held.push((client, (kind, post)));
            } else {
                drained.push((kind, post));
            }
        }
        if !held.is_empty() {
            rb_self.outbox().held_for_clients.extend(held);
        }
        let kinds: Vec<String> = drained.iter().map(|(kind, _)| kind.clone()).collect();
        let taken = kinds.iter().filter(|k| *k != SKIPPED).count();
        let plan = delivery_plan(&kinds);
        let commands = ruby.ary_new_capa(plan.len());
        let post = |i: usize| drained[i].1.write(ruby);
        let verb = |name: &str| ruby.to_symbol(name).as_value();
        for step in plan {
            let _ = match step {
                Step::Post(i, first) => commands.push((verb(&drained[i].0), post(i), first)),
                Step::RunJobs => commands.push((verb("run_jobs"),)),
                Step::Hold(claims, phases) => {
                    let claims: Claims = claims.into_iter().map(|i| drained[i].1.int(HANDLE) as u32).collect();
                    let phases: Phases = phases
                        .into_iter()
                        .map(|i| {
                            let p = &drained[i].1;
                            (p.int(HANDLE) as u32, p.text("phase"), !matches!(p.field("ok"), Some(d) if *d != Datum::Bool(true)))
                        })
                        .collect();
                    commands.push((verb("hold"), claims, phases))
                }
                Step::TryActivate => commands.push((verb("try_activate"),)),
                Step::Released(fetches, broadcasts, messages, replies) => {
                    let repliers: Vec<i64> = replies.into_iter().map(|i| drained[i].1.int(HANDLE)).collect();
                    commands.push((verb("released"), (fetches, broadcasts, messages, repliers)))
                }
                Step::Owner(owners) => {
                    // (…by parent, in the order each first posted, each one's in the order posted)
                    let mut nested: Vec<(i64, Vec<usize>)> = Vec::new();
                    let mut direct = Vec::new();
                    for i in owners {
                        let p = &drained[i].1;
                        let parent = Some(p.int("parent_worker")).filter(|&w| w != 0).or_else(|| rb_self.worker_parent(p.int(HANDLE)));
                        match parent {
                            Some(w) => match nested.iter_mut().find(|(n, _)| *n == w) {
                                Some((_, posts)) => posts.push(i),
                                None => nested.push((w, vec![i])),
                            },
                            None => direct.push(i),
                        }
                    }
                    for (w, posts) in nested {
                        let _ = commands.push((verb("to_parent"), w, ruby.ary_from_iter(posts.into_iter().map(post))));
                    }
                    if direct.is_empty() {
                        continue;
                    }
                    commands.push((verb("to_owner"), ruby.ary_from_iter(direct.into_iter().map(post))))
                }
            };
        }
        (taken, commands)
    }
    // #drain_released(fetches, broadcasts, messages, repliers) -> whether a reply to a broadcast or a message to a service
    // worker was among them: what the answers of a drain let go of (`outbox_take`'s `:released`) — `fetches` fetches,
    // `broadcasts` broadcasts and `messages` messages, and a message posted to each of `repliers`, its worker's own tally
    // too, so what a worker hands back when it dies (`reap_worker`) is exactly what it still owes.
    fn drain_released(&self, fetches: usize, broadcasts: usize, messages: usize, repliers: Vec<i64>) -> bool {
        self.release(FETCH, fetches);
        self.release(BROADCAST, broadcasts);
        self.release(MESSAGE, messages);
        self.release(POSTED, repliers.len());
        if !repliers.is_empty() {
            self.worker_posts_answered(repliers);
        }
        broadcasts + messages > 0
    }
}

// A claim held — its worker — and a lifecycle phase — its worker, the phase, and its outcome.
type Claims = Vec<u32>;
type Phases = Vec<(u32, String, bool)>;

#[derive(Default)]
pub(crate) struct HeldChanges {
    batches: Vec<(Claims, Phases)>,
}

impl WorkerHost {
    fn held(&self) -> MutexGuard<'_, HeldChanges> {
        self.held_changes.lock().unwrap_or_else(PoisonError::into_inner)
    }
    // #changes_hold(claims, phases) -> the phases to apply at once: a drain's claims and phases held for the window's next
    // step, in order, where it has a claim or something is held already — the phases ride with the claims, so a claim is
    // in place before the 'activated' after it is observable — else its phases, which nothing of the window's orders.
    fn changes_hold(&self, claims: Claims, phases: Phases) -> Phases {
        let mut held = self.held();
        if claims.is_empty() && held.batches.is_empty() {
            return phases;
        }
        if !(claims.is_empty() && phases.is_empty()) {
            held.batches.push((claims, phases));
            self.counts.held.store(true, std::sync::atomic::Ordering::Release);
        }
        Vec::new()
    }
    // #changes_held? -> whether any is held: work pending, which a settle steps for.
    fn changes_held(&self) -> bool {
        self.counts.held.load(std::sync::atomic::Ordering::Acquire)
    }
    // #changes_take -> those held, in the order held — `[claims, phases]` each — none held after.
    fn changes_take(&self) -> Vec<(Claims, Phases)> {
        let mut held = self.held();
        self.counts.held.store(false, std::sync::atomic::Ordering::Release);
        std::mem::take(&mut held.batches)
    }
}

pub(crate) fn define(class: magnus::RClass) -> Result<(), magnus::Error> {
    use magnus::{method, Module};
    class.define_method("changes_hold", method!(WorkerHost::changes_hold, 2))?;
    class.define_method("changes_held?", method!(WorkerHost::changes_held, 0))?;
    class.define_method("changes_take", method!(WorkerHost::changes_take, 0))?;
    class.define_method("outbox_post", method!(WorkerHost::outbox_post, 1))?;
    class.define_method("<<", method!(WorkerHost::outbox_post, 1))?;
    class.define_method("outbox_empty?", method!(WorkerHost::outbox_empty, 0))?;
    class.define_method("outbox_clear", method!(WorkerHost::outbox_clear, 0))?;
    class.define_method("outbox_wait", method!(WorkerHost::outbox_wait, 1))?;
    class.define_method("outbox_take", method!(WorkerHost::outbox_take, 1))?;
    class.define_method("drain_released", method!(WorkerHost::drain_released, 4))?;
    class.define_method("outbox_release", method!(WorkerHost::outbox_release, 1))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(kinds: &[&str]) -> Vec<Step> {
        delivery_plan(&kinds.iter().map(|k| (*k).to_owned()).collect::<Vec<_>>())
    }

    #[test]
    fn a_drain_is_taken_in_the_order_of_its_stages_each_in_posted_order() {
        let p = plan(&["message", "fetch_response", "port_here", "sw_job_event", "broadcast", "fr_start", "fr_close", "__error", "bcack", "__timing"]);
        assert_eq!(
            p,
            vec![
                Step::Post(4, false),
                Step::Post(2, false),
                Step::RunJobs,
                Step::Post(1, false),
                Step::Post(5, false),
                Step::Post(6, false),
                // (…the fetch answered and the stream ended, the broadcast acknowledged, and the two replies — a script
                // fetch's timing none)
                Step::Released(2, 1, 0, vec![0, 7]),
                Step::Owner(vec![0, 7, 9]),
            ]
        );
    }

    #[test]
    fn a_client_message_posted_after_a_claim_comes_after_it() {
        let p = plan(&["sw_client_msg", "sw_claim", "sw_client_msg", "port_msg", "sw_phase", "sw_try_activate", "sw_try_activate"]);
        assert_eq!(p, vec![Step::RunJobs, Step::Hold(vec![1], vec![4]), Step::TryActivate, Step::Post(3, true), Step::Post(0, false), Step::Post(2, true)]);
        // (…and a drain of a message alone samples what is held from an earlier one, which comes before it)
        assert_eq!(plan(&["sw_client_msg", "swack"]), vec![Step::RunJobs, Step::Hold(vec![], vec![]), Step::Post(0, false), Step::Released(0, 0, 1, vec![])]);
    }

    #[test]
    fn a_port_closed_comes_after_the_messages_posted_before_it() {
        let p = plan(&["port_here", "port_msg", "port_closed", "port_msg"]);
        assert_eq!(p[0], Step::Post(0, false));
        assert_eq!(&p[p.len() - 3..], &[Step::Post(1, false), Step::Post(3, false), Step::Post(2, false)]);
    }

    #[test]
    fn a_drain_that_only_wakes_the_window_plans_nothing() {
        assert!(plan(&["sw_job_event"]).is_empty());
        assert!(plan(&[]).is_empty());
    }

    #[test]
    fn a_phase_is_held_behind_a_claim_and_applied_at_once_with_none() {
        let host = WorkerHost::new(String::new());
        assert_eq!(host.changes_hold(vec![], vec![(1, "install".into(), true)]), vec![(1, "install".to_owned(), true)]);
        assert!(!host.changes_held());
        assert!(host.changes_hold(vec![1], vec![]).is_empty());
        // (…a phase after a claim held rides behind it, though it came in a drain of its own)
        assert!(host.changes_hold(vec![], vec![(1, "activate".into(), true)]).is_empty());
        assert!(host.changes_held());
        assert_eq!(host.changes_take(), vec![(vec![1], vec![]), (vec![], vec![(1, "activate".to_owned(), true)])]);
        assert!(!host.changes_held());
    }
}
