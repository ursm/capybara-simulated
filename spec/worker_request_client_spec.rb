# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# A worker is the client of the requests it makes as the network judges them — its own origin, which a blob: worker's
# URL does not say (its creator's) and a data: worker's is opaque — so a font a data: worker loads is a CORS request of
# `null`, which a response with no Access-Control-Allow-Origin fails, where a blob: worker of the page's origin loads it
# same-origin. Chrome 156 alike (measured 2026-12-11: the four results below).
RSpec.describe 'a worker as the client of its requests' do
  include PollUntil

  let(:font) { File.binread(File.join(__dir__, 'fixtures/fonts/Ahem.woff2')) }
  let(:app) {
    lambda {|env|
      case env['PATH_INFO']
      when '/ahem.woff2' then [200, {'content-type' => 'font/woff2'}, [font]]
      when '/cors.woff2' then [200, {'content-type' => 'font/woff2', 'access-control-allow-origin' => '*'}, [font]]
      else [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset="utf-8"><body>page']]
      end
    }
  }

  it "loads a font as its own origin's, an opaque one's a CORS request of null" do
    session = simulated_session(app)
    session.visit '/'
    session.execute_script(<<~JS)
      window.got = [];
      for (const path of ['/ahem.woff2', '/cors.woff2']) {
        const code = "(async () => { try { const f = new FontFace('a', 'url(" + location.origin + path + ")'); await f.load(); " +
          "postMessage(self.origin + ' ' + f.status); } catch (e) { postMessage(self.origin + ' ' + e.name); } })()";
        new Worker('data:text/javascript,' + encodeURIComponent(code)).onmessage = (e) => { window.got.push(`${path} data ${e.data}`); };
        new Worker(URL.createObjectURL(new Blob([code], { type: 'text/javascript' }))).onmessage = (e) => { window.got.push(`${path} blob ${e.data}`); };
      }
    JS
    expect(poll_until { (got = session.evaluate_script('window.got')).size == 4 && got.sort }).to eq(
      [
        '/ahem.woff2 blob http://www.example.com loaded',
        '/ahem.woff2 data null NetworkError',
        '/cors.woff2 blob http://www.example.com loaded',
        '/cors.woff2 data null loaded'
      ]
    )
  end
end
