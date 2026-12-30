# frozen_string_literal: true

# When something comes, told by the page's timers: `performance.now()` counts the real time a page's scripts run for beside
# the time its event loop has reached, and on a loaded machine that is anything.
module PageTimers
  # JavaScript that defines `timed(step)`, a function that answers how long ago it was made, in ms, to the nearest `step`: by
  # which of the timers it set, halfway between one step and the next, have fired (…for the first 40 steps).
  TIMED = <<~JS
    const timed = (step) => {
      let at = 0;
      for (let n = 1; n <= 40; n++) setTimeout(() => { at = n * step; }, (n - 0.5) * step);
      return () => at;
    };
  JS
end
