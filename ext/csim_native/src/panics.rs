// The panics of this process, caught or not, whatever thread they were on. A panic is a bug, but one is caught where it can
// be — an op's thrown as an Error the page may catch (dom.rs `guarded_op`), a decoder's a broken image — so whoever judges
// a page by its running at all asks this (`Native.panics`; the WPT gate's crashtests).

use std::sync::atomic::{AtomicU32, Ordering};

static PANICS: AtomicU32 = AtomicU32::new(0);

// Each counted by the panic hook from now on, before the hook there was tells of it.
pub(crate) fn count() {
    let told = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        PANICS.fetch_add(1, Ordering::Relaxed);
        told(info);
    }));
}
pub(crate) fn panics_for_ruby() -> u32 {
    PANICS.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    #[test]
    fn counts_one_that_is_caught() {
        super::count();
        let before = super::panics_for_ruby();
        assert!(std::panic::catch_unwind(|| panic!("counted")).is_err());
        assert!(super::panics_for_ruby() > before);
    }
}
