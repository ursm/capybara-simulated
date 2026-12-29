# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/every_host_local'
require_relative 'support/poll_until'

# A page setting the `src` of a frame that shows another origin's document to that document's URL with a fragment: a fragment
# navigation (HTML "navigate"), which keeps the document, whoever begins it — how a page hands an embedded widget a message.
# Chrome 159 and Firefox 162 both. Where they part, 2026-12-30: the `<iframe>` hears a `load` in Chrome, as the WPT has it, so
# that the page does not learn where the frame was — not in Firefox, nor in HTML; and the URL the frame is at already makes an
# entry of its own in Chrome and in HTML (which replaces the one there is only of an initiator of the same origin), where Firefox
# replaces it.
RSpec.describe 'a fragment navigation of a frame of another origin', :every_host_local do
  let(:requests) { [] }
  let(:session) {
    simulated_session(->(env) {
      requests << env['HTTP_HOST']
      page = env['HTTP_HOST'] == 'widget.test' ? <<~INNER : '<iframe src="http://widget.test/"></iframe>'
        <script>
          const log = [];
          for (const type of ['load', 'popstate', 'hashchange']) addEventListener(type, () => log.push(type + location.hash));
          addEventListener('message', (e) => e.source.postMessage(log, '*'));
        </script>
      INNER
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8>#{page}"]]
    })
  }

  # The events of the frame after its `src` is set to each of `urls` in turn, how many `load`s its element heard, and by how
  # many entries the history grew.
  def navigate(*urls)
    session.visit 'http://page.test/'
    requests.clear
    session.evaluate_async_script(<<~JS, urls)
      const [urls, done] = arguments, frame = document.querySelector('iframe'), before = history.length;
      let loads = 0;
      frame.onload = () => { loads++; };
      onmessage = (e) => done([e.data, loads, history.length - before]);
      const next = () => {
        if (urls.length === 0) return frame.contentWindow.postMessage('', '*');
        frame.src = urls.shift();
        setTimeout(next, 50);
      };
      next();
    JS
  end

  it 'keeps its document' do
    expect(navigate('http://widget.test/#a')).to eq([%w[load popstate#a hashchange#a], 1, 1])
    expect(requests).to eq([])
  end

  it 'makes an entry for the URL the frame is at too' do
    expect(navigate('http://widget.test/#a', 'http://widget.test/#a')).to eq([%w[load popstate#a hashchange#a popstate#a], 2, 2])
  end
end
