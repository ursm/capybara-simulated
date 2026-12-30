# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# A `<style>` fires `load` once its sheet's `@import`s are in (HTML "update a style block") — the `@import`s the style
# engine's parse took: one after a rule it refuses still imports (CSS Syntax: a rule that does not parse is dropped, its
# state not moved on), one after a `@layer` statement that follows an `@import` does not (the rules that may import are
# over). The second a `?slow` import's server takes (reported as a server's sleep, as the WPT harness's `trickle` pipe
# reports one) is the observable: Chrome waits for the sheets it imports, and loads one with none at once.
RSpec.describe 'a style block waiting on its @imports' do
  let(:fetched) { [] }
  let(:app) {
    lambda {|env|
      if env['PATH_INFO'].end_with?('.css')
        fetched << env['PATH_INFO']
        Capybara::Simulated::SleepHook.slept(1) if env['QUERY_STRING'] == 'slow'
        [200, {'content-type' => 'text/css'}, ['p { color: rgb(1, 2, 3) }']]
      else
        [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body><p>x</p>']]
      end
    }
  }

  def load_after(css)
    s = simulated_session(app).tap {|session| session.visit '/' }
    s.execute_script(<<~JS)
      window.waited = null;
      const style = document.createElement('style'), at = performance.now();
      style.onload = () => { window.waited = performance.now() - at; };
      style.textContent = #{css.to_json};
      document.head.append(style);
    JS
    poll_until { s.evaluate_script('window.waited') }
  end

  it 'waits for an @import after a rule the parser drops' do
    expect(load_after("@foo; @import '/b.css?slow';")).to be >= 1000
    expect(load_after("!!! {} @import '/c.css?slow';")).to be >= 1000
    expect(load_after("@\\69mport '/k.css?slow';")).to be >= 1000
  end

  it 'waits for none past the rules that may import, nor in a comment' do
    expect(load_after("@import '/d.css'; @layer x; @import '/e.css?slow';")).to be < 1000
    expect(load_after("/* @import '/f.css?slow'; */ p {}")).to be < 1000
  end

  # Telling which `@import`s a block waits for fetches none of them: a document with no browsing context fetches nothing
  # (Chrome: no request), and an import's Resource Timing entry is filed when the cascade fetches it, not inside the
  # `append` that connected the block (Chrome: none there).
  it 'fetches nothing to learn what it waits for' do
    s = simulated_session(app).tap {|session| session.visit '/' }
    got = s.evaluate_script(<<~JS)
      (() => {
        const d = document.implementation.createHTMLDocument('');
        const inert = d.createElement('style');
        inert.textContent = "@import '/inert.css';";
        d.head.append(inert);
        const style = document.createElement('style');
        style.textContent = "@import '/rt.css';";
        document.head.append(style);
        return performance.getEntriesByType('resource').map((e) => e.name);
      })()
    JS
    expect(got).to eq([])
    expect(fetched).not_to include('/inert.css')
  end

  # An `@import` chain of `no-store` sheets, each 100 ms on its server, the last importing itself: each fetched once, the
  # link loaded once the last is in. Each was fetched again as its level was handed over, the asset memo keeping no
  # `no-store` response: 500 ms where the server really sleeps. Chrome 159: 304 ms, Firefox 162: 366, one request each
  # (csim-bench wk65 `G1`, two levels and the self-import).
  it 'fetches each sheet of a no-store @import chain once' do
    chain = lambda {|env|
      fetched << env['QUERY_STRING']
      next [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body><p>x</p>']] unless env['PATH_INFO'] == '/c.css'

      Capybara::Simulated::SleepHook.slept(0.1)
      n    = env['QUERY_STRING'].to_i
      body = "@import '/c.css?#{n > 1 ? n - 1 : 1}';"
      [200, {'content-type' => 'text/css', 'cache-control' => 'no-store'}, [body]]
    }
    s = simulated_session(chain).tap {|session| session.visit '/' }
    fetched.clear
    s.execute_script(<<~JS)
      window.waited = null;
      const link = document.createElement('link'), at = document.timeline.currentTime;
      link.rel = 'stylesheet';
      link.href = '/c.css?3';
      link.onload = () => { window.waited = Math.round(document.timeline.currentTime - at); };
      document.head.append(link);
    JS
    # (…on the document's timeline, the virtual clock's: `performance.now()` has its page's own script time on top, which a
    # loaded machine stretches)
    expect(poll_until { s.evaluate_script('window.waited') }).to be_between(295, 400)
    expect(fetched).to eq(%w[3 2 1])
  end

  # …and once however many sheets import it together: a second link's import of the same `no-store` sheet joins the
  # first's flight, its answer kept for it. It was fetched again for each owner: four requests. Chrome 159 and Firefox
  # 162: one — and a link made once those are gone fetches it again (csim-bench wk65 `G9`, `G10`).
  it 'fetches a no-store sheet two links import together once' do
    imports = lambda {|env|
      fetched << env['PATH_INFO']
      case env['PATH_INFO']
      when '/i.css'
        Capybara::Simulated::SleepHook.slept(0.1)
        [200, {'content-type' => 'text/css', 'cache-control' => 'no-store'}, ['p { color: rgb(1, 2, 3) }']]
      when %r{\A/l\d\.css\z} then [200, {'content-type' => 'text/css'}, ["@import '/i.css';"]]
      else [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body><p>x</p>']]
      end
    }
    s = simulated_session(imports).tap {|session| session.visit '/' }
    s.execute_script(<<~JS)
      window.loaded = 0;
      for (const href of ['/l1.css', '/l2.css']) {
        const link = Object.assign(document.createElement('link'), {rel: 'stylesheet', href});
        link.onload = () => { loaded++; };
        document.head.append(link);
      }
    JS
    poll_until { s.evaluate_script('loaded') == 2 }
    expect(fetched.count('/i.css')).to eq(1)
    s.execute_script(<<~JS)
      for (const link of document.querySelectorAll('link')) link.remove();
      const link = Object.assign(document.createElement('link'), {rel: 'stylesheet', href: '/l3.css'});
      link.onload = () => { loaded++; };
      document.head.append(link);
    JS
    poll_until { s.evaluate_script('loaded') == 3 }
    expect(fetched.count('/i.css')).to eq(2)
  end

  # …its failure theirs both: a 503 the two joined fails them both, and a link made once they are gone fetches it again
  # (Chrome 159 and Firefox 162 `o0 o2 n=2`, csim-bench wk65 `G11` errJoin; csim fetched it for each, and applied it).
  it 'fails the imports that joined a no-store sheet whose response failed, and fetches it again later' do
    imports = lambda {|env|
      fetched << env['PATH_INFO']
      case env['PATH_INFO']
      when '/i.css'
        Capybara::Simulated::SleepHook.slept(0.1)
        status = fetched.count('/i.css') == 1 ? 503 : 200
        [status, {'content-type' => 'text/css', 'cache-control' => 'no-store'}, ['p { order: 7 }']]
      when %r{\A/l\d\.css\z} then [200, {'content-type' => 'text/css'}, ["@import '/i.css';"]]
      else [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body><p>x</p>']]
      end
    }
    s = simulated_session(imports).tap {|session| session.visit '/' }
    s.execute_script(<<~JS)
      window.done = 0;
      for (const href of ['/l1.css', '/l2.css']) {
        const link = Object.assign(document.createElement('link'), {rel: 'stylesheet', href});
        link.onload = link.onerror = () => { done++; };
        document.head.append(link);
      }
    JS
    poll_until { s.evaluate_script('done') == 2 }
    expect([fetched.count('/i.css'), s.evaluate_script("getComputedStyle(document.querySelector('p')).order")]).to eq([1, '0'])
    s.execute_script(<<~JS)
      for (const link of document.querySelectorAll('link')) link.remove();
      const link = Object.assign(document.createElement('link'), {rel: 'stylesheet', href: '/l3.css'});
      link.onload = link.onerror = () => { done++; };
      document.head.append(link);
    JS
    poll_until { s.evaluate_script('done') == 3 }
    expect([fetched.count('/i.css'), s.evaluate_script("getComputedStyle(document.querySelector('p')).order")]).to eq([2, '7'])
  end

  # (…its new document's own load of it, the old one's over: Chrome 159 and Firefox 162)
  it 'fires one load where it is moved into a frame with an @import under way' do
    s = simulated_session(app).tap {|session| session.visit '/' }
    s.evaluate_async_script(<<~JS)
      const frame = Object.assign(document.createElement('iframe'), {srcdoc: '<p>x', onload: () => arguments[0]()});
      window.frame = frame;
      document.body.append(frame);
    JS
    got = s.evaluate_async_script(<<~JS)
      const done = arguments[0], style = document.createElement('style');
      let loads = 0;
      style.textContent = "@import '/b.css?slow';";
      style.onload = () => { loads++; };
      document.head.append(style);
      setTimeout(() => {
        frame.contentDocument.head.append(style);
        setTimeout(() => done([loads, getComputedStyle(frame.contentDocument.querySelector('p')).color]), 2500);
      }, 100);
    JS
    expect(got).to eq([1, 'rgb(1, 2, 3)'])
  end
end
