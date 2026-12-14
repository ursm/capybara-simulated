require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# requestIdleCallback's callbacks are the event loop's work as its timers are: one requested on a page with nothing else
# pending wakes the driver's loop (an animation frame's does), so neither it nor a timer set after it is left unrun.
RSpec.describe 'requestIdleCallback' do
  it 'keeps the event loop stepping, the idle callback and a later timer alike' do
    page = <<~HTML
      <!DOCTYPE html><meta charset="utf-8"><body><script>
        window.n = 0;
        requestIdleCallback(() => { n++; });
        setTimeout(() => { document.body.insertAdjacentHTML('beforeend', '<p id="late">late</p>'); }, 300);
      </script>
    HTML
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] })
    s.visit '/'
    expect(s).to have_css('#late', wait: 2)
    expect(s.evaluate_script('n')).to eq(1)
  end

  # §5.4 `timeRemaining()`: the callback's own work is time gone of its idle period, what every library that works
  # through a queue in idle time asks between its items, and one after it is left to the next (§5.5). Bounded here, as
  # it never ended.
  it 'runs out while a callback works, the next left to the next idle period' do
    page = <<~HTML
      <!DOCTYPE html><meta charset="utf-8"><body><script>
        window.log = [];
        requestIdleCallback((deadline) => {
          const first = deadline.timeRemaining(), t = performance.now();
          while (deadline.timeRemaining() > 0 && performance.now() - t < 2000);
          log.push(first > 0 && first <= 50, deadline.timeRemaining(), performance.now() - t);
        });
        requestIdleCallback((deadline) => { log.push(deadline.timeRemaining() > 0); });
      </script>
    HTML
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] })
    s.visit '/'
    first, left, took, later = poll_until { (l = s.evaluate_script('log')).size == 4 && l }
    expect([first, left, later]).to eq([true, 0, true])
    expect(took).to be < 2000
  end
end
