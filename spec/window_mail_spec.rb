# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# Whom a `storage` event and a BroadcastChannel post reach is the engine's (storage_areas.rs `changed`,
# broadcast_channels.rs `bcPost`, window_mail.rs): each delivery a task queued as the change or the post is made — HTML
# "queue a global task on the DOM manipulation task source" — in the isolate's other documents and, as its event loop
# next runs, in the session's other windows.
RSpec.describe 'storage events and BroadcastChannel posts as tasks' do
  frame = <<~HTML
    <!doctype html><meta charset="utf-8">
    <script>
      addEventListener('storage', (e) => top.got.push(`storage:${e.key}=${e.newValue}@${e.storageArea === localStorage ? 'local' : 'session'}`));
      new BroadcastChannel('c').onmessage = (e) => top.got.push('frame:' + e.data);
    </script>
  HTML
  page = <<~HTML
    <!doctype html><meta charset="utf-8">
    <script>window.got = [];</script>
    <iframe src="/frame"></iframe>
  HTML
  app = ->(env) { [200, {'content-type' => 'text/html'}, [env['PATH_INFO'] == '/frame' ? frame : page]] }

  let(:session) {
    s = simulated_session(app)
    s.visit('/')
    s
  }

  it "fires a frame's storage event ahead of a timer set after the change" do
    session.execute_script(<<~JS)
      setTimeout(() => {
        localStorage.setItem('k', 'v');
        sessionStorage.setItem('s', 'w');
        setTimeout(() => got.push('timer'), 0);
      }, 0);
    JS
    poll_until { session.evaluate_script('got.length') == 3 }
    expect(session.evaluate_script('got')).to eq(%w[storage:k=v@local storage:s=w@session timer])
  end

  # (…a frame's task queued by its container's `load` handler in its place among the page's, though the frame's own
  # load task — ahead of its document's others — was queued after it: timers.rs `agent_first_by`)
  it "fires the storage event of a change the frame's load handler made ahead of a timer set after it" do
    session.execute_script(<<~JS)
      const frame = document.createElement('iframe');
      frame.src = '/frame';
      frame.onload = () => {
        got.length = 0;
        localStorage.setItem('loaded', '1');
        setTimeout(() => got.push('timer'), 0);
      };
      document.body.append(frame);
    JS
    poll_until { session.evaluate_script('got.includes("timer")') }
    expect(session.evaluate_script('got')).to eq(%w[storage:loaded=1@local storage:loaded=1@local timer])
  end

  # Chrome 157 and Firefox 159 (measured 2026-12-08): a zero timer set after the post runs ahead of its deliveries — the
  # posting realm's own channel's too — and a 4 ms one after them.
  it "delivers a post to a frame's channel and the page's in creation order, behind a zero timer set after it" do
    session.execute_script(<<~JS)
      new BroadcastChannel('c').onmessage = (e) => got.push('page:' + e.data);
      const poster = new BroadcastChannel('c');
      setTimeout(() => {
        poster.postMessage('a');
        poster.postMessage('b');
        setTimeout(() => got.push('zero'), 0);
        setTimeout(() => got.push('four'), 4);
      }, 0);
    JS
    poll_until { session.evaluate_script('got.length') == 6 }
    expect(session.evaluate_script('got')).to eq(%w[zero frame:a page:a frame:b page:b four])
  end

  it "delivers a post to its own realm's channel behind a zero timer set after it" do
    session.execute_script(<<~JS)
      document.querySelector('iframe').remove();
      new BroadcastChannel('own').onmessage = (e) => got.push('page:' + e.data);
      setTimeout(() => {
        new BroadcastChannel('own').postMessage('a');
        setTimeout(() => got.push('zero'), 0);
        setTimeout(() => got.push('four'), 4);
      }, 0);
    JS
    poll_until { session.evaluate_script('got.length') == 3 }
    expect(session.evaluate_script('got')).to eq(%w[zero page:a four])
  end

  it 'reaches no channel from one made in a frame removed before' do
    session.execute_script(<<~JS)
      new BroadcastChannel('d').onmessage = (e) => got.push('page:' + e.data);
      const frame = document.querySelector('iframe');
      const Channel = frame.contentWindow.BroadcastChannel;
      frame.remove();
      new Channel('d').postMessage('detached');
      new BroadcastChannel('d').postMessage('live');
    JS
    poll_until { session.evaluate_script('got.length') > 0 }
    expect(session.evaluate_script('got')).to eq(%w[page:live])
  end

  it "fires another window's localStorage change at this one's documents, a lone surrogate kept, and not its sessionStorage's" do
    session.execute_script("addEventListener('storage', (e) => got.push(`page:${e.key}=${[...e.newValue].map((c) => c.charCodeAt(0).toString(16))}`))")
    other = session.open_new_window
    session.within_window(other) do
      session.visit('/')
      session.execute_script("sessionStorage.setItem('s', 'w'); localStorage.setItem('k', 'a\\ud800')")
    end
    poll_until { session.evaluate_script('got.length') == 2 }
    expect(session.evaluate_script("got.map((line) => line.replace('\\ud800', '<d800>'))")).to contain_exactly('page:k=61,d800', 'storage:k=a<d800>@local')
  end

  it "delivers another window's post to this one's channels, and its own to none of its poster" do
    session.execute_script("new BroadcastChannel('c').onmessage = (e) => got.push('page:' + e.data)")
    other = session.open_new_window
    session.within_window(other) do
      session.visit('/')
      session.execute_script("const c = new BroadcastChannel('c'); c.onmessage = (e) => got.push('poster:' + e.data); c.postMessage('x')")
      poll_until { session.evaluate_script('got.length') == 1 }
      expect(session.evaluate_script('got')).to eq(%w[frame:x])
    end
    poll_until { session.evaluate_script('got.length') == 2 }
    expect(session.evaluate_script('got')).to eq(%w[frame:x page:x])
  end

  # (…the session's service workers, which one window hosts, hear every window's posts by the same relay)
  it "relays another window's post to this one's workers" do
    session.execute_script(<<~JS)
      const source = "const c = new BroadcastChannel('c'); c.onmessage = (e) => postMessage('worker:' + e.data); postMessage('ready');";
      new Worker(URL.createObjectURL(new Blob([source], {type: 'text/javascript'}))).onmessage = (e) => got.push(e.data);
    JS
    poll_until { session.evaluate_script('got.includes("ready")') }
    other = session.open_new_window
    session.within_window(other) do
      session.visit('/')
      session.execute_script("new BroadcastChannel('c').postMessage('x')")
    end
    poll_until { session.evaluate_script('got.length') == 3 }
    expect(session.evaluate_script('got')).to contain_exactly('ready', 'frame:x', 'worker:x')
  end

  # (…a post reaches the channels there are as it is made: one another window takes later, as its event loop next
  # runs, is for none made since — broadcast_channels.rs `made_so_far`)
  it "delivers another window's post to no channel made after it, nor to a document loaded after it" do
    other = session.open_new_window
    session.within_window(other) { session.visit('/') }
    session.execute_script("new BroadcastChannel('late').postMessage('early')")
    session.within_window(other) do
      session.execute_script("new BroadcastChannel('late').onmessage = (e) => got.push('late:' + e.data)")
      session.execute_script("new BroadcastChannel('late').postMessage('own')")
      poll_until { session.evaluate_script('got.length') > 0 }
      expect(session.evaluate_script('got')).to eq(%w[late:own])
    end
  end
end
