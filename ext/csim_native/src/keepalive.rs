// The keepalive requests a session has under way, each of a fetch group: its environment's — a document's (a realm's of
// the session, the page's and its frames' anew with each document the page shows) or a worker's. Fetch's "inflight
// keepalive bytes": the bodies of a group's requests may not pass 64 KiB (Fetch "fetch" step 12.3: a keepalive request
// whose body would take it past is a network error), so one group's beacons spend none of another's quota. The host
// starts a request (`reserve`), notes its answer on whatever thread it ran (`answered`), and ends it (`release`) as its
// client, if it is there still, takes that: a script sees no bytes come free while it runs, whatever thread was fast.

use rustc_hash::FxHashMap;
use std::sync::{LazyLock, Mutex, MutexGuard};

// The quota of a fetch group (Fetch: 64 kibibytes).
const QUOTA: u64 = 64 * 1024;

// A request under way: its session, the realm (a worker's: its handle, negated) whose fetch group it is of, and the
// size of its body — and whether its answer has come, which its client is still to take.
struct Request {
    session: u64,
    realm: i32,
    size: u64,
    answered: bool,
}

#[derive(Default)]
struct Registry {
    // (…one counter for sessions and requests alike: each only needs to be unique)
    next: u64,
    requests: FxHashMap<u64, Request>,
}

static REGISTRY: LazyLock<Mutex<Registry>> = LazyLock::new(Default::default);
fn lock() -> MutexGuard<'static, Registry> {
    REGISTRY.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

// A keepalive request of `size` bytes begun in the fetch group of realm `realm` of session `session`: its number, or
// None where they would take the group past its quota.
pub(crate) fn reserve(session: u64, realm: i32, size: u64) -> Option<u64> {
    let mut reg = lock();
    let inflight: u64 = reg.requests.values().filter(|r| (r.session, r.realm) == (session, realm)).map(|r| r.size).sum();
    inflight.checked_add(size).filter(|&total| total <= QUOTA)?;
    reg.next += 1;
    let request = reg.next;
    reg.requests.insert(request, Request { session, realm, size, answered: false });
    Some(request)
}
// …answered: the realm whose fetch group it is of, which is to take its answer — None for one let go meanwhile, with its
// document or its session.
pub(crate) fn answered(request: u64) -> Option<i32> {
    let mut reg = lock();
    let r = reg.requests.get_mut(&request)?;
    r.answered = true;
    Some(r.realm)
}
// …ended, its bytes in flight no more: whether it was under way, and not let go meanwhile.
pub(crate) fn release(request: u64) -> bool {
    lock().requests.remove(&request).is_some()
}
// The fetch groups of `session` with a request whose answer is still to come, each once.
pub(crate) fn groups(session: u64) -> Vec<i32> {
    let mut groups: Vec<i32> = lock().requests.values().filter(|r| r.session == session && !r.answered).map(|r| r.realm).collect();
    groups.sort_unstable();
    groups.dedup();
    groups
}
// The page of `session` shows another document, its frames gone with the one before: what they have under way answers
// no one and spends nothing of the quota of the documents to come, whatever realms they take.
pub(crate) fn retire_page(session: u64) {
    lock().requests.retain(|_, r| r.session != session || r.realm < 0);
}
// …a worker of it, `handle`, gone: what it has under way let go.
pub(crate) fn retire_worker(session: u64, handle: i32) {
    lock().requests.retain(|_, r| (r.session, r.realm) != (session, -handle));
}
// Every request of `session` let go (a test's reset, the window disposed): one still running spends nothing of the next
// one's quota as it ends.
pub(crate) fn clear(session: u64) {
    lock().requests.retain(|_, r| r.session != session);
}

// — for the host —
pub(crate) fn session_new_for_ruby() -> u64 {
    let mut reg = lock();
    reg.next += 1;
    reg.next
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fetch_group_spends_its_own_quota() {
        let session = session_new_for_ruby();
        let a = reserve(session, 0, 60 * 1024).unwrap();
        assert_eq!(reserve(session, 0, 5 * 1024), None);
        // (…another environment's group a quota of its own: a frame's, a worker's)
        assert!(reserve(session, 1, 60 * 1024).is_some());
        let worker = reserve(session, -1, 60 * 1024).unwrap();
        assert_eq!(groups(session), [-1, 0, 1]);
        // (…its answer come, its bytes are in flight till its client takes it)
        assert_eq!(answered(a), Some(0));
        assert_eq!((groups(session), reserve(session, 0, 5 * 1024)), (vec![-1, 1], None));
        assert_eq!((release(a), release(a), answered(a)), (true, false, None));
        assert!(reserve(session, 0, 64 * 1024).is_some());
        // (…the page's document gone, its frames' groups with it and no worker's)
        let old = reserve(session, 2, 60 * 1024).unwrap();
        retire_page(session);
        assert_eq!(groups(session), [-1]);
        assert!(reserve(session, 2, 60 * 1024).is_some());
        assert_eq!((answered(old), release(old)), (None, false));
        assert_eq!(reserve(session, 2, 5 * 1024), None);
        assert!(release(worker));
        let gone = reserve(session, -1, 60 * 1024).unwrap();
        retire_worker(session, 1);
        assert_eq!((answered(gone), groups(session)), (None, vec![2]));
        clear(session);
        assert!(groups(session).is_empty() && reserve(session, 0, 64 * 1024).is_some());
        assert_eq!(reserve(session, 3, u64::MAX), None);
    }
}
