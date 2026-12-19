// Work done with the GVL released, so that Ruby's other threads — a worker's, a fetch's — run meanwhile.
//
// `rb_thread_call_without_gvl2` is the call, which never raises across these frames (the plain one takes the thread's
// interrupts first, by a longjmp). It runs NOTHING while any interrupt is flagged for the thread, though, and the
// timer's flag is one: set every 10 ms on the thread that holds the GVL while another waits for it, it says no more than
// that the thread's time slice is being counted. So a wait was skipped — or, worse, run with the GVL held — exactly
// where the thread it waits for had just been woken and stood waiting for the GVL: the window's step went on without
// the answer of the worker it had asked something, which then took the message a poll of real time later, at wherever
// the window's clock had got to. The flags are taken first here, then (`rb_thread_check_ints`, under `protect`): the
// timer's counted — the GVL handed over where the slice is spent — and the call made again; an exception Ruby has for
// the thread (Thread#raise, Thread#kill, a Timeout, a signal's trap that raises) is the `Err` its method raises, `f`
// not run.

use std::ffi::c_void;

// `f` run with the GVL released. It touches no Ruby object.
pub(crate) fn without_gvl<F: FnOnce() -> R, R>(f: F) -> Result<R, magnus::Error> {
    released(f, None::<&fn()>)
}
// …and `interrupt` called where Ruby interrupts the thread meanwhile — on whichever thread does, Ruby's timer thread
// among them, which holds no GVL: it ends `f`'s wait at once and touches no Ruby object either. The interrupt itself is
// Ruby's to raise once back in Ruby code.
pub(crate) fn without_gvl_interruptibly<F: FnOnce() -> R, R, I: Fn() + Sync>(interrupt: &I, f: F) -> Result<R, magnus::Error> {
    released(f, Some(interrupt))
}
fn released<F: FnOnce() -> R, R, I: Fn() + Sync>(f: F, interrupt: Option<&I>) -> Result<R, magnus::Error> {
    struct Job<F, R> {
        f: Option<F>,
        r: Option<R>,
    }
    unsafe extern "C" fn run<F: FnOnce() -> R, R>(data: *mut c_void) -> *mut c_void {
        // SAFETY: `data` is the `Job` below, alive for the call.
        let job = unsafe { &mut *data.cast::<Job<F, R>>() };
        job.r = Some((job.f.take().expect("run once"))());
        std::ptr::null_mut()
    }
    unsafe extern "C" fn unblock<I: Fn() + Sync>(data: *mut c_void) {
        // SAFETY: `data` is the caller's `interrupt`, alive while the call it unblocks runs.
        (unsafe { &*data.cast::<I>() })();
    }
    let mut job = Job { f: Some(f), r: None };
    loop {
        // SAFETY: `run` is handed its own `Job` and `unblock` the caller's `interrupt`; neither touches a Ruby object.
        unsafe {
            match interrupt {
                Some(interrupt) => rb_sys::rb_thread_call_without_gvl2(Some(run::<F, R>), (&raw mut job).cast(), Some(unblock::<I>), std::ptr::from_ref(interrupt).cast_mut().cast()),
                None => rb_sys::rb_thread_call_without_gvl2(Some(run::<F, R>), (&raw mut job).cast(), None, std::ptr::null_mut()),
            };
        }
        if let Some(r) = job.r.take() {
            return Ok(r);
        }
        magnus::rb_sys::protect(|| {
            // SAFETY: called with the GVL, on a Ruby thread; what it raises is `protect`'s to catch.
            unsafe { rb_sys::rb_thread_check_ints() };
            rb_sys::Qnil as rb_sys::VALUE
        })?;
    }
}
