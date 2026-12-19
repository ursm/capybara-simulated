require_relative 'spec_helper'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# `navigator.serviceWorker.ready` resolves with the registration matching its client's CREATION URL (Service Workers
# §3.4.4: "Match Service Worker Registration given storage key and client's creation URL") — the URL its document was
# made at, which history.pushState leaves. A page made outside a scope that pushes a URL into it is not that
# registration's client; one made inside it that pushes a URL out still is.
RSpec.describe 'ServiceWorkerContainer ready' do
  let(:app) {
    page = '<!DOCTYPE html><html><body></body></html>'
    lambda {|env|
      case env['PATH_INFO']
      when '/sw.js' then [200, {'content-type' => 'text/javascript'}, ['']]
      else [200, {'content-type' => 'text/html'}, [page]]
      end
    }
  }

  def ready_after_push(from, to)
    session = simulated_session(app)
    session.visit from
    session.execute_script(<<~JS)
      globalThis.__ready = null;
      history.pushState(null, '', #{to.inspect});
      navigator.serviceWorker.register('/sw.js', {scope: '/a/'}).then(async reg => {
        const w = reg.installing || reg.waiting || reg.active;
        await new Promise(res => { if (w.state === 'activated') return res(); w.addEventListener('statechange', () => { if (w.state === 'activated') res(); }); });
        // (…a barrier past the activation: `ready` resolves in the task that activates, or never)
        const settled = navigator.serviceWorker.ready.then(r => 'ready ' + new URL(r.scope).pathname);
        globalThis.__ready = await Promise.race([settled, new Promise(res => setTimeout(() => res('pending'), 500))]);
      });
    JS
    poll_until { session.evaluate_script('globalThis.__ready !== null') }
    session.evaluate_script('globalThis.__ready')
  end

  it 'stays pending for a page made outside the scope that pushed a URL into it' do
    expect(ready_after_push('/out', '/a/x')).to eq('pending')
  end

  it 'resolves for a page made inside the scope that pushed a URL out of it' do
    expect(ready_after_push('/a/in', '/out')).to eq('ready /a/')
  end
end
