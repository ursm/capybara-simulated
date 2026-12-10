require 'capybara/simulated'
require 'rusty_racer'
require_relative 'support/session_teardown'
require_relative 'support/every_host_local'

# A WindowProxy's `postMessage` — of a same-origin frame or a cross-origin one — takes its arguments as Window's own
# operation takes them (Web IDL overload resolution): a third argument picks the legacy form, whatever the second is, so
# an options dictionary or `undefined` there is a target origin that does not parse — a SyntaxError — and the options
# dictionary's members are read as its conversion reads them, `transfer` (StructuredSerializeOptions') before
# `targetOrigin`, once each. Chrome 158 and Firefox 162 alike.
RSpec.describe "a WindowProxy's postMessage arguments", :app_answers_every_host do
  let(:app) {
    lambda do |env|
      body = env['PATH_INFO'] == '/frame' ? '<p>frame</p>' : '<iframe src=/frame></iframe><iframe src=http://b.test/frame></iframe>'
      [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8>#{body}"]]
    end
  }
  let(:session) { simulated_session(app) }

  before do
    session.visit 'http://a.test/page'
    session.execute_script(<<~JS)
      window.probe = (w) => {
        const out = [];
        const t = (f) => { try { f(); out.push('ok'); } catch (e) { out.push(e.name); } };
        t(() => w.postMessage('x', { targetOrigin: '*' }, []));
        t(() => w.postMessage('x', undefined, undefined));
        t(() => w.postMessage('x', null));
        const read = [];
        w.postMessage('x', { get targetOrigin() { read.push('targetOrigin'); return '*'; }, get transfer() { read.push('transfer'); return []; } });
        return [out, read];
      };
    JS
  end

  it 'resolves the overloads as Window does, through a same-origin frame' do
    expect(session.evaluate_script('probe(frames[0])')).to eq([%w[SyntaxError SyntaxError ok], %w[transfer targetOrigin]])
  end

  it 'resolves the overloads as Window does, through a cross-origin frame' do
    expect(session.evaluate_script('probe(frames[1])')).to eq([%w[SyntaxError SyntaxError ok], %w[transfer targetOrigin]])
  end
end
