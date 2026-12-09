# frozen_string_literal: true

require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/session_teardown'

# A File the user picked is the file as it was when it was picked (File API §4's snapshot state, blob_data.rs): a read
# of one changed on disk since fails with a NotReadableError, of one gone with a NotFoundError (§7.1) — and whatever
# would send or copy its bytes fails with it, where the bytes were silently none: a request with it as its body is a
# network error, its blob URL's fetch too, and a form's submission of it submits nothing. Chrome does all of this
# (measured 2026-12-09, Chrome 158); Firefox 162 reads what the file holds now.
RSpec.describe 'a picked file changed or gone since it was picked' do
  let(:dir) { Dir.mktmpdir('csim-picked') }
  let(:path) { File.join(dir, 'picked.txt') }
  let(:posted) { [] }
  let(:app) {
    lambda {|env|
      case env['PATH_INFO']
      when '/echo' then [200, {'content-type' => 'text/plain'}, [env['rack.input'].read]]
      when '/submit'
        posted << env['rack.input'].read
        [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><title>submitted</title>']]
      else
        [200, {'content-type' => 'text/html'}, [<<~HTML]]
          <!doctype html><meta charset=utf-8><title>form</title>
          <form method=post action=/submit enctype=multipart/form-data><input type=file id=fu name=fu><button id=go>go</button></form>
        HTML
      end
    }
  }
  let(:session) { simulated_session(app) }

  after { FileUtils.remove_entry(dir) }

  before do
    File.binwrite(path, 'AAAAAAAAAA')
    session.visit '/'
    session.attach_file('fu', path)
    session.execute_script("window.f = document.getElementById('fu').files[0]; window.part = f.slice(2, 5);")
  end

  # What each use of the file comes to: a value, or the name of what it failed with.
  def uses
    session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const named = (p) => p.then((v) => v, (e) => e.name);
      const reader = new Promise((res) => { const r = new FileReader(); r.onload = () => res(r.result); r.onerror = () => res(r.error.name); r.readAsText(f); });
      const xhr = new Promise((res) => { const x = new XMLHttpRequest(); x.open('POST', '/echo'); x.onload = () => res(x.responseText); x.onerror = () => res('error'); x.send(f); });
      const form = new FormData(); form.append('f', f);
      const clone = structuredClone(f);
      Promise.all([
        named(f.text()), named(part.text()), reader, named(new Blob([f]).text()),
        named(fetch('/echo', {method: 'POST', body: f}).then((r) => r.text())),
        named(fetch('/echo', {method: 'POST', body: form}).then((r) => r.text()).then((t) => /A+/.exec(t)[0])),
        xhr, named(fetch(URL.createObjectURL(f)).then((r) => r.text())),
        named(clone.text()), [clone.name, clone.size, f.size].join(' ')
      ]).then(done);
    JS
  end

  it 'reads and sends its bytes while it is the file that was picked' do
    expect(uses).to eq(['AAAAAAAAAA', 'AAA'] + ['AAAAAAAAAA'] * 7 + ['picked.txt 10 10'])
  end

  # (…the same size at another time is another file: its modification time is part of what was picked)
  it 'fails every read with a NotReadableError, and every request with a network error, once it changed' do
    File.binwrite(path, 'BBBBBBBBBB')
    File.utime(Time.now + 5, Time.now + 5, path)
    expect(uses).to eq(%w[NotReadableError NotReadableError NotReadableError NotReadableError TypeError TypeError error TypeError NotReadableError] + ['picked.txt 10 10'])
  end

  it 'fails them once it grew, its size the one it was picked with' do
    File.binwrite(path, 'AAAAAAAAAAAAAAAAAAAA')
    expect(uses.values_at(0, 1, 4, 9)).to eq(['NotReadableError', 'NotReadableError', 'TypeError', 'picked.txt 10 10'])
  end

  it 'fails every read with a NotFoundError once it is gone' do
    File.delete(path)
    expect(uses).to eq(%w[NotFoundError NotFoundError NotFoundError NotFoundError TypeError TypeError error TypeError NotFoundError] + ['picked.txt 10 10'])
  end

  it 'submits nothing of a form that carries it, as a fetch of it sends nothing' do
    File.binwrite(path, 'AAAAAAAAAAAAAAAAAAAA')
    expect { session.find('#go').click }.to raise_error(IOError, /NotReadableError/)
    expect(posted).to be_empty
    File.delete(path)
    expect { session.find('#go').click }.to raise_error(IOError, /NotFoundError/)
    expect(posted).to be_empty
  end

  it 'holds no bytes of a large file until they are asked for' do
    File.open(path, 'wb') {|f| f.truncate(64 * 1024 * 1024) }
    session.attach_file('fu', path)
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0], big = document.getElementById('fu').files[0];
      big.slice(1024, 1028).arrayBuffer().then((b) => done([big.size, structuredClone(big).size, b.byteLength]));
    JS
    expect(got).to eq([64 * 1024 * 1024, 64 * 1024 * 1024, 4])
  end
end
