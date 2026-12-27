# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/every_host_local'
require_relative 'support/session_teardown'

# `navigator.storage` (the Storage Standard's StorageManager): the usage the engine counts of what the session's IndexedDB,
# caches and localStorage hold (storage_manager.rs), a quota that is the same everywhere, and no persistence.
RSpec.describe 'StorageManager' do
  let(:html) { '<!doctype html><meta charset="utf-8"><body>' }
  let(:session) { simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }) }

  def run(body)
    session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      (async () => { #{body} })().then(done, (e) => done(`${e.name}: ${e.message}`));
    JS
  end

  # (…a quota of 10 GiB: Firefox's answer, Chrome's that and the usage over it; and `false` for both, headless Chrome's
  # answers, Firefox's `persist()` waiting for the user)
  it 'answers a quota, a usage and no persistence, in a window and a worker' do
    session.visit('/')
    got = run(<<~JS)
      const {storage} = navigator;
      const worker = new Worker(URL.createObjectURL(new Blob([`
        navigator.storage.estimate().then(async (e) => postMessage([e, await navigator.storage.persisted(), 'persist' in navigator.storage]));
      `])));
      const answered = new Promise((resolve) => { worker.onmessage = (e) => resolve(e.data); });
      return [
        await storage.estimate(), await storage.persisted(), await storage.persist(), await storage.persisted(),
        String(storage), storage === navigator.storage,
        await answered
      ];
    JS
    estimate = {'quota' => 10 * (1024**3), 'usage' => 0}
    expect(got).to eq([estimate, false, false, false, '[object StorageManager]', true, [estimate, false, false]])
  end

  it 'counts what IndexedDB, the caches and localStorage hold, and what is deleted no more' do
    session.visit('/')
    got = run(<<~JS)
      const usages = [], measure = async () => { usages.push((await navigator.storage.estimate()).usage); };
      const settled = (request, event = 'success') => new Promise((resolve) => { request['on' + event] = () => resolve(request.result); });
      const opening = indexedDB.open('d');
      opening.onupgradeneeded = () => opening.result.createObjectStore('store');
      const db = await settled(opening);
      await measure();
      const tx = db.transaction('store', 'readwrite');
      tx.objectStore('store').put(new Uint8Array(50000), 'key');
      await settled(tx, 'complete');
      await measure();
      await (await caches.open('c')).put('/r', new Response('x'.repeat(1000000)));
      await measure();
      localStorage.setItem('k', 'v'.repeat(999));
      await measure();
      localStorage.clear();
      await measure();
      await caches.delete('c');
      await measure();
      db.close();
      await settled(indexedDB.deleteDatabase('d'));
      await measure();
      return usages;
    JS
    made, put, cached, stored, cleared, uncached, deleted = got
    expect(made).to be > 0
    expect(put - made).to be_between(50_000, 51_000)
    expect(cached - put).to be_between(1_000_000, 1_001_000)
    expect(stored - cached).to eq(2000)
    expect([cleared, uncached, deleted]).to eq([cached, put, 0])
  end

  context 'with its workers' do
    let(:session) {
      worker = <<~JS
        const answer = (to) => navigator.storage.estimate().then((e) => to.postMessage(e.usage));
        onmessage = (e) => answer(e.source ?? self);
        onconnect = (e) => answer(e.ports[0]);
      JS
      simulated_session(->(env) {
        next [200, {'content-type' => 'text/javascript'}, [worker]] if env['PATH_INFO'] == '/worker.js'

        [200, {'content-type' => 'text/html'}, [html]]
      })
    }

    it 'answers one usage in a window and in each of them' do
      session.visit('/')
      got = run(<<~JS)
        const usage = (from) => new Promise((resolve) => { from.onmessage = (e) => resolve(e.data); });
        localStorage.setItem('k', 'v'.repeat(999));
        await (await caches.open('c')).put('/r', new Response('x'.repeat(5000)));
        const dedicated = new Worker('/worker.js'), shared = new SharedWorker('/worker.js');
        const usages = [navigator.storage.estimate().then((e) => e.usage), usage(dedicated), usage(shared.port), usage(navigator.serviceWorker)];
        dedicated.postMessage('');
        (await navigator.serviceWorker.register('/worker.js')).installing.postMessage('');
        return Promise.all(usages);
      JS
      expect(got.uniq).to match([be_between(7000, 8000)])
      expect(got.size).to eq(4)
    end
  end

  it 'answers from a task' do
    session.visit('/')
    expect(run(<<~JS)).to eq(%w[microtasks estimate])
      const log = [];
      const estimated = navigator.storage.estimate().then(() => log.push('estimate'));
      Promise.resolve().then(() => {}).then(() => {}).then(() => log.push('microtasks'));
      await estimated;
      return log;
    JS
  end

  context 'in a sandboxed frame' do
    let(:html) {
      <<~HTML
        <!doctype html><meta charset="utf-8"><body><script>
        if (window === top) {
          onmessage = (e) => { document.body.append(e.data); };
          const frame = document.createElement('iframe');
          frame.sandbox = 'allow-scripts';
          frame.src = '/frame';
          document.body.append(frame);
        } else {
          Promise.all(['estimate', 'persisted', 'persist'].map((m) => navigator.storage[m]().catch((e) => `${m} ${e.name}`)))
            .then((all) => parent.postMessage(all.join(', '), '*'));
        }
        </script>
      HTML
    }

    it 'rejects with a TypeError: an opaque origin has no storage' do
      session.visit('/')
      expect(session).to have_text('estimate TypeError, persisted TypeError, persist TypeError')
    end
  end

  it 'is not there out of a secure context', :every_host_local do
    session.visit('http://a.test/')
    expect(session.evaluate_script('[typeof StorageManager, "storage" in navigator]')).to eq(['undefined', false])
  end
end
