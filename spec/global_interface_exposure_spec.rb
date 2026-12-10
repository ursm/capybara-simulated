require 'capybara/simulated'
require 'rusty_racer'
require_relative 'support/session_teardown'

# An interface object on the global — and a legacy factory function, a namespace object, a [LegacyWindowAlias] — is a
# property Web IDL makes writable and configurable but not enumerable (§3.7, §3.13), so `for (p in self)` lists none of
# them: of a window, a frame's window, and a worker's scope alike (dom/interface-objects.html, and Chrome / Firefox).
RSpec.describe 'interface objects on the global' do
  let(:app) {
    lambda do |_env|
      [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><iframe srcdoc="<p>frame"></iframe>']]
    end
  }
  let(:session) { simulated_session(app) }

  # The names a global enumerates, each starting with a capital — the interfaces' names, as no attribute's is.
  let(:enumerated) { 'Object.keys(%s).filter((k) => /^[A-Z]/.test(k))' }

  before do
    session.visit '/'
    session.has_css?('iframe')
  end

  it 'leaves them out of a window\'s enumeration, and keeps them there' do
    shape = session.evaluate_script(<<~JS)
      (() => {
        const d = Object.getOwnPropertyDescriptor(window, 'Node');
        return [#{format(enumerated, 'window')}, d.writable, d.enumerable, d.configurable, typeof window.SVGMatrix, typeof Option];
      })()
    JS
    expect(shape).to eq([[], true, false, true, 'function', 'function'])
  end

  it 'leaves them out of a frame\'s window\'s enumeration' do
    expect(session.evaluate_script(format(enumerated, 'frames[0]'))).to eq([])
  end

  it 'leaves them out of a worker scope\'s enumeration' do
    session.execute_script(<<~JS)
      const source = `postMessage(#{format(enumerated, 'self')})`;
      new Worker(URL.createObjectURL(new Blob([source]))).onmessage = (e) => { window.enumerated = e.data; };
    JS
    session.document.synchronize { raise Capybara::ExpectationNotMet if session.evaluate_script('window.enumerated').nil? }
    expect(session.evaluate_script('window.enumerated')).to eq([])
  end
end
