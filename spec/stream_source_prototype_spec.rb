# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# The streams the bindings make for a page — a body's, a Blob's, an empty `text` stream — hand the Streams polyfill their
# underlying sources, which it reads as WebIDL dictionaries, through their prototype chains: a page's (or a legacy
# polyfill's) `Object.prototype.type` / `.cancel` / `.highWaterMark` is no member of theirs. Chrome and Firefox make
# theirs with no script dictionary at all.
RSpec.describe "the bindings' own streams" do
  let(:app) {
    ->(env) {
      if env['PATH_INFO'] == '/data'
        [200, {'content-type' => 'text/plain'}, ['payload']]
      else
        [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><p>x</p>']]
      end
    }
  }

  it "read none of what a page put on Object.prototype" do
    session = simulated_session(app)
    session.visit '/'
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      let hijacked = false;
      Object.prototype.type = 'not-a-stream-type';
      Object.prototype.cancel = function () { hijacked = true; };
      Object.prototype.highWaterMark = -1;
      (async () => {
        const text = await (await fetch('/data')).text();
        const body = await new Response((await fetch('/data')).body).text();
        const blob = await new Response(new Blob(['blob']).stream()).text();
        const reader = (await fetch('/data')).body.getReader();
        await reader.cancel();
        return [text, body, blob, hijacked];
      })().then(done, (e) => done('threw: ' + e.message)).finally(() => {
        delete Object.prototype.type;
        delete Object.prototype.cancel;
        delete Object.prototype.highWaterMark;
      });
    JS
    expect(got).to eq(['payload', 'payload', 'blob', false])
  end
end
