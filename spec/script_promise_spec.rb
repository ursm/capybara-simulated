# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A script the test runs that comes to a promise is waited for, as WebDriver's "execute script" says ("promise-calling
# execute a function body … Upon fulfillment of scriptPromise with value v, resolve promise with value v. Upon rejection of
# scriptPromise with value r, reject promise with value r") and Capybara's Selenium driver does in Chrome 159 and Firefox
# 162, whose answers the figures here are.
RSpec.describe 'a script that comes to a promise' do
  let(:app) {
    lambda {|env|
      body = env['PATH_INFO'] == '/' ? '<p id="p">x</p><iframe id="f" src="/f"></iframe>' : '<p id="q">in</p>'
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=\"utf-8\">#{body}"]]
    }
  }
  let(:session) { simulated_session(app).tap {|s| s.visit '/' } }
  let(:javascript_error) { RustyRacer::RuntimeError }

  it 'answers with what it is fulfilled with, once it is' do
    expect(session.evaluate_script('Promise.resolve(5)')).to eq(5)
    expect(session.evaluate_script('new Promise((resolve) => setTimeout(() => resolve(7), 5000))')).to eq(7)
    expect(session.evaluate_script('new Promise((resolve) => requestAnimationFrame(() => resolve("frame")))')).to eq('frame')
    expect(session.evaluate_script('Promise.resolve(Promise.resolve(9))')).to eq(9)
    expect(session.evaluate_script('Promise.resolve()')).to be_nil
    expect(session.evaluate_script('fetch("/x").then((r) => r.status)')).to eq(200)
  end

  it 'takes any thenable for one, but none held in an array or an object' do
    expect(session.evaluate_script('({then(resolve) { resolve(3); }})')).to eq(3)
    expect(session.evaluate_script('Object.assign(() => 1, {then(resolve) { resolve(4); }})')).to eq(4)
    expect(session.evaluate_script('({then: 5, a: 1})')).to eq('then' => 5, 'a' => 1)
    expect(session.evaluate_script('[Promise.resolve(1), 2]')).to eq([{}, 2])
    expect(session.evaluate_script('({a: Promise.resolve(1)})')).to eq('a' => {})
    expect(session.evaluate_script('Promise.resolve([Promise.resolve(1)])')).to eq([{}])
  end

  it 'reads the `then` of what the script returned once' do
    session.execute_script('window.reads = 0; window.lazy = {get then() { reads++; return (resolve) => resolve("then"); }}')
    expect(session.evaluate_script('lazy')).to eq('then')
    expect(session.evaluate_script('reads')).to eq(1)
  end

  it 'raises what it is rejected with, no unhandled rejection of the page’s' do
    session.execute_script('window.unhandled = 0; addEventListener("unhandledrejection", () => { unhandled++; })')
    expect { session.evaluate_script('Promise.reject(new TypeError("no"))') }.to raise_error(javascript_error, /TypeError: no/)
    expect { session.evaluate_script('Promise.reject("text")') }.to raise_error(javascript_error, /text/)
    expect { session.evaluate_script('Promise.reject()') }.to raise_error(javascript_error)
    expect { session.evaluate_script('new Promise((_, reject) => setTimeout(() => reject(new Error("late")), 50))') }.to raise_error(javascript_error, /late/)
    expect { session.evaluate_script('({then(resolve, reject) { reject(new Error("bad")); }})') }.to raise_error(javascript_error, /bad/)
    expect { session.evaluate_script('({get then() { throw new Error("getter"); }})') }.to raise_error(javascript_error, /getter/)
    expect(session.evaluate_script('unhandled')).to eq(0)
  end

  it 'answers with elements as nodes' do
    paragraph = session.evaluate_script('Promise.resolve(document.querySelector("p"))')
    expect(paragraph).to be_a(Capybara::Node::Element).and(have_attributes(tag_name: 'p'))
    expect(session.evaluate_script('Promise.resolve({all: document.querySelectorAll("p")})')['all'].map {|e| e[:id] }).to eq(['p'])
    expect(session.evaluate_script('Promise.resolve(arguments[0])', paragraph)[:id]).to eq('p')
    expect(paragraph.evaluate_script('new Promise((resolve) => setTimeout(() => resolve(this.id), 100))')).to eq('p')
  end

  it 'is waited for in a frame and in another window, a promise of another realm’s too' do
    session.within_frame('f') do
      expect(session.evaluate_script('new Promise((resolve) => setTimeout(() => resolve(document.querySelector("p")), 100))')[:id]).to eq('q')
      expect(session.evaluate_script('parent.Promise.resolve(3)')).to eq(3)
    end
    session.within_window(session.open_new_window) do
      session.visit '/w'
      expect(session.evaluate_script('new Promise((resolve) => setTimeout(() => resolve(document.querySelector("p")), 100))')[:id]).to eq('q')
      expect { session.evaluate_script('Promise.reject(new Error("no"))') }.to raise_error(javascript_error, /no/)
    end
  end

  # …and the value of any script is as its microtasks leave it, Chrome's and Firefox's `[1, 2]`.
  it 'answers once the microtasks of the script have run' do
    expect(session.evaluate_script('(() => { const a = [1]; Promise.resolve().then(() => a.push(2)); return a; })()')).to eq([1, 2])
  end

  # An `execute_script`'s is what it returns: the text is a function's body.
  it 'is waited for by execute_script where the script returns it' do
    expect(session.execute_script('return new Promise((resolve) => setTimeout(() => { window.returned = 1; resolve(); }, 300))')).to be_nil
    expect(session.evaluate_script('window.returned')).to eq(1)
    session.execute_script('new Promise((resolve) => setTimeout(() => { window.dropped = 1; resolve(); }, 3000))')
    expect(session.evaluate_script('window.dropped')).to be_nil
    expect { session.execute_script('return Promise.reject(new Error("no"))') }.to raise_error(javascript_error, /no/)
    expect { session.execute_script('Promise.reject(new Error("no"))') }.not_to raise_error
    session.execute_script('if (true) return; window.after = 1')
    expect(session.evaluate_script('window.after')).to be_nil
  end

  it 'is an asynchronous script’s value where its callback is given one' do
    expect(session.evaluate_async_script('arguments[0](new Promise((resolve) => setTimeout(() => resolve(5), 100)))')).to eq(5)
    expect { session.evaluate_async_script('arguments[0](Promise.reject(new Error("given")))') }.to raise_error(javascript_error, /given/)
    expect { session.evaluate_async_script('return Promise.reject(new Error("returned"))') }.to raise_error(javascript_error, /returned/)
    Capybara.using_wait_time(0.2) do
      expect { session.evaluate_async_script('return Promise.resolve(5)') }.to raise_error(Capybara::Simulated::ScriptTimeoutError)
    end
  end

  # WebDriver's script timeout, 30 s, which Capybara's Selenium driver leaves a synchronous script: its own wait time is an
  # asynchronous one's.
  it 'raises a script timeout where it never settles, whatever the wait time' do
    Capybara.using_wait_time(0) { expect(session.evaluate_script('new Promise((resolve) => setTimeout(() => resolve(7), 500))')).to eq(7) }
    stub_const('Capybara::Simulated::Browser::SCRIPT_TIMEOUT', 0.2)
    expect { session.evaluate_script('new Promise(() => {})') }.to raise_error(Capybara::Simulated::ScriptTimeoutError)
    expect { session.execute_script('return new Promise(() => {})') }.to raise_error(Capybara::Simulated::ScriptTimeoutError)
    expect(session.evaluate_script('1 + 1')).to eq(2)
  end

  # (Firefox: "Document was unloaded"; Chrome: "aborted by navigation")
  it 'raises where the document goes before it settles' do
    expect { session.evaluate_script('new Promise(() => { location.href = "/next"; })') }.to raise_error(javascript_error, /document was unloaded/)
    expect(session.current_path).to eq('/next')
  end

  # (…a frame that keeps its Window as its initial about:blank goes on to its `src`)
  it 'raises where the document goes and its window stays' do
    session = simulated_session(->(env) { [200, {'content-type' => 'text/html'}, [env['PATH_INFO'] == '/f' ? '<p>in' : '<!doctype html><div style="height: 9000px"></div><iframe id="f" loading="lazy" src="/f"></iframe>']] })
    session.visit '/'
    session.within_frame('f') do
      script = 'new Promise(() => { window.kept = true; setTimeout(() => parent.scrollTo(0, 9000), 0); })'
      expect { session.evaluate_script(script) }.to raise_error(javascript_error, /document was unloaded/)
      expect(session.evaluate_script('[window.kept, location.pathname]')).to eq([true, '/f'])
    end
  end

  # The driver's own: a timer runs on the virtual clock, so none that is due is waited for.
  it 'waits no real time for a timer' do
    session
    allow(Capybara::Simulated).to receive(:pause).and_call_original
    expect(session.evaluate_script('new Promise((resolve) => setTimeout(() => resolve(1), 0))')).to eq(1)
    expect(Capybara::Simulated).not_to have_received(:pause)
  end
end
