# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A frame's `parent` and `top`, read from the window that is both, is that window itself (HTML §7.2.2: one WindowProxy
# per browsing context), whichever origin the frame is of: a same-origin frame's answered the frame realm's own proxy
# of it, which is no object of the page's — `frames[0].parent === window` was false.
RSpec.describe 'a frame window proxy' do
  it 'answers this window itself for its parent and top, of either origin' do
    app = ->(env) {
      if env['PATH_INFO'] == '/f'
        [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><p>f']]
      else
        [200, {'content-type' => 'text/html'}, [<<~HTML]]
          <!DOCTYPE html><meta charset=utf-8>
          <iframe src="/f"></iframe><iframe src="http://other.test/f"></iframe>
        HTML
      end
    }
    s = simulated_session(app)
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      [0, 1].map((i) => [frames[i].parent === window, frames[i].top === window, frames[i].window === frames[i]])
    JS
    expect(got).to eq([[true, true, true], [true, true, true]])
  end

  # …and read from any property of a window of the same origin, or of a frame's container, and written to one: a pop-up finds
  # itself in what its opener kept (`opener.popup === window`), a frame its own element (`el.contentWindow === window`), as in
  # Chrome 159 and Firefox 162 (2026-12-28).
  it 'answers a window kept in a property of another as the window itself' do
    own = <<~HTML
      <script>
        const host = window.opener ?? parent, kept = window.opener ? 'popup' : 'framed';
        const own = [host[kept] === window, host[kept] === self, Object.getOwnPropertyDescriptor(host, kept).value === window, host[kept].document === document, host.host === host];
        host[kept + 'Set'] = window;
        Object.defineProperty(host, kept + 'Defined', { value: window });
        own.push(host[kept + 'Set'] === window, host[kept + 'Defined'] === window, Object.getOwnPropertyDescriptor(host, kept + 'Defined').value === window);
        const elements = [...host.document.querySelectorAll('iframe, object')];
        own.push(elements.findIndex((el) => el.contentWindow === window), !window.frameElement || frameElement.contentWindow === window);
        host[kept + 'Told'] = own.join();
      </script>
    HTML
    pages = {
      '/' => <<~HTML,
        <iframe id="f"></iframe><iframe id="g"></iframe><object id="o" data="/none"></object>
        <script>
          window.host = window;
          window.framed = g.contentWindow;
          g.src = '/own';
          window.popup = open('/own');
        </script>
      HTML
      '/own' => own
    }
    s = simulated_session(->(env) { [pages.key?(env['PATH_INFO']) ? 200 : 404, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body>#{pages[env['PATH_INFO']]}"]] })
    s.visit '/'
    s.evaluate_async_script('const done = arguments[0], wait = () => (window.popupTold && window.framedTold ? done() : setTimeout(wait, 10)); wait()')
    expect(s.evaluate_script('[popupTold, framedTold]')).to eq(["#{(['true'] * 8).join(',')},-1,true", "#{(['true'] * 8).join(',')},1,true"])
    expect(s.evaluate_script('[popupSet === popup, popupDefined === popup, framedSet === g.contentWindow, framedSet === frames[1], framedDefined === framed]')).to all(be(true))
    getter = "Object.getOwnPropertyDescriptor(HTMLIFrameElement.prototype, 'contentWindow').get"
    expect(s.evaluate_script("[#{getter}.name, #{getter}.length, String(#{getter}), f.contentWindow === frames[0], document.createElement('iframe').contentWindow]")).to eq(
      ['get contentWindow', 0, 'function get contentWindow() { [native code] }', true, nil]
    )
    expect(s.evaluate_script("(() => { try { #{getter}.call(document.body); } catch (e) { return e.name; } })()")).to eq('TypeError')
  end
  # …one whose frame is gone since is the same object still, defined so that it cannot change or not (Chrome 159 and
  # Firefox 162, 2026-12-28).
  it 'answers a window kept in a property of another as the same once its frame is removed' do
    s = simulated_session(->(env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8>#{'<iframe src="/f"></iframe>' * 2 if env['PATH_INFO'] == '/'}"]] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const [keeper, kept] = [frames[0], frames[1]], [, frame] = document.querySelectorAll('iframe');
        keeper.kept = kept;
        Object.defineProperty(keeper, 'fixed', { value: kept });
        frame.remove();
        return [keeper.kept === kept, keeper.fixed === kept, Object.getOwnPropertyDescriptor(keeper, 'fixed').value === kept, kept.closed];
      })()
    JS
    expect(got).to eq([true, true, true, true])
  end
end
