# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'
require_relative 'support/engine_global'

# Clipboard, ClipboardItem and ScreenOrientation, generated from their IDL. The figures are headless Chrome's, but where
# the spec decides: a ClipboardItem's key is a MIME type (Chrome takes "bogus"), its options' presentationStyle an
# enumeration ("unspecified" by default; Chrome has no attribute), its types the same frozen array each time; supports()
# knows the optional text/uri-list this clipboard holds (Chrome: false); readText() of a clipboard with no text is
# '', as Chrome and Firefox have it (measured 2026-12-24: an empty one's, and one's of an image or markup alone) over the
# draft's NotFoundError; write() refuses a type no page may write — by its essence, so a key or a Blob type with parameters
# (`text/plain;charset=utf-8`, writeText's own) writes, where Chrome refuses it.
RSpec.describe 'Clipboard bindings', engine_global: true do
  # (…a PNG of one pixel: `write()` refuses what doesn't decode)
  let(:png_bytes) { 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M/wHwAEBgIApD5fRAAAAABJRU5ErkJggg=='.unpack1('m').bytes }
  let(:app) {
    lambda do |env|
      body  = "<script>const png = (bytes = #{png_bytes}) => new Blob([new Uint8Array(bytes)], {type: 'image/png'});</script>"
      body += '<iframe src="/blank"></iframe>' if env['PATH_INFO'] == '/framed'
      [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=\"utf-8\"><body>#{body}"]]
    end
  }
  let(:session) {
    s = simulated_session(app)
    s.visit('/')
    s.driver.grant_permissions('clipboard-read', 'clipboard-write')
    s
  }

  it 'is what its IDL says' do
    got = session.evaluate_script(<<~JS)
      (() => {
        const error = (f) => { try { f(); return 'none'; } catch (e) { return e.name + ': ' + e.message; } };
        const item = new ClipboardItem({'text/plain': 'a', 'image/png': new Blob(['x'])});
        return [
          error(() => new ClipboardItem()),
          error(() => new ClipboardItem({})),
          error(() => new ClipboardItem({'bogus': 'a'})),
          error(() => new ClipboardItem({'text/plain': 'a'}, {presentationStyle: 'x'})),
          [item.types, item.types === item.types, Object.isFrozen(item.types), item.presentationStyle],
          ['text/plain', 'text/html', 'image/png', 'image/jpeg', 'web text/custom', 'web bogus', 'text/uri-list', 'image/svg+xml', 'TEXT/plain', 'text/plain;charset=utf-8', 'web text/custom;a=b', 'web TEXT/Custom'].map((t) => ClipboardItem.supports(t)),
          error(() => new Clipboard()),
          [Object.prototype.toString.call(navigator.clipboard), navigator.clipboard === navigator.clipboard, navigator.clipboard instanceof EventTarget],
          error(() => new ScreenOrientation()),
          [screen.orientation.type, screen.orientation.angle, screen.orientation === screen.orientation, Object.getOwnPropertyNames(ScreenOrientation.prototype).sort()]
        ];
      })()
    JS
    expect(got).to eq([
      "TypeError: Failed to construct 'ClipboardItem': 1 argument required, but only 0 present.",
      "TypeError: Failed to construct 'ClipboardItem': Empty dictionary argument",
      "TypeError: Failed to construct 'ClipboardItem': Invalid MIME type 'bogus'.",
      "TypeError: Failed to construct 'ClipboardItem': Failed to read the 'presentationStyle' property from 'ClipboardItemOptions': The provided value 'x' is not a valid enum value of type PresentationStyle.",
      [['text/plain', 'image/png'], true, true, 'unspecified'],
      [true, true, true, false, true, false, true, true, false, false, false, true],
      "TypeError: Failed to construct 'Clipboard': Illegal constructor",
      ['[object Clipboard]', true, true],
      "TypeError: Failed to construct 'ScreenOrientation': Illegal constructor",
      ['landscape-primary', 0, true, %w[angle constructor lock onchange type unlock]]
    ])
  end

  it 'reads and writes the clipboard as the spec says' do
    session.execute_script(<<~JS)
      window.got = [];
      const settle = (p) => p.then((v) => v, (e) => e.name + ': ' + e.message);
      (async () => {
        const item = new ClipboardItem({'text/plain': 'a'});
        const blob = await item.getType('text/plain');
        got.push([blob instanceof Blob, blob.type, await blob.text()]);
        got.push(await settle(item.getType('text/html')));
        got.push(await settle(new ClipboardItem({'text/plain': new Blob(['a'], {type: 'text/html'})}).getType('text/plain').then((b) => b.type)));
        got.push(await settle(navigator.clipboard.write([{}])));
        got.push(await settle(navigator.clipboard.writeText()));
        got.push(await settle(screen.orientation.lock('x')));
        got.push(await settle(screen.orientation.lock('portrait')));
        await navigator.clipboard.writeText('héllo');
        got.push(await navigator.clipboard.readText());
        const [read] = await navigator.clipboard.read();
        got.push(read.types);
        await navigator.clipboard.write([new ClipboardItem({'text/html': '<b>x</b>', 'text/plain': 'x'})]);
        got.push(await settle(read.getType('text/plain')));
        got.push((await navigator.clipboard.read())[0].types);
        got.push(await settle(navigator.clipboard.write([new ClipboardItem({'application/zip': new Blob(['z'], {type: 'application/zip'})})])));
        await navigator.clipboard.write([new ClipboardItem({'image/png': png()})]);
        got.push(await settle(navigator.clipboard.readText()));
        got.push('done');
      })();
    JS
    expect(poll_until { session.evaluate_script("window.got.at(-1) === 'done' && window.got") }).to eq([
      [true, 'text/plain', 'a'],
      "NotFoundError: Failed to execute 'getType' on 'ClipboardItem': The type was not found",
      'text/html',
      "TypeError: Failed to execute 'write' on 'Clipboard': parameter 1 is not of type 'ClipboardItem'.",
      "TypeError: Failed to execute 'writeText' on 'Clipboard': 1 argument required, but only 0 present.",
      "TypeError: Failed to execute 'lock' on 'ScreenOrientation': The provided value 'x' is not a valid enum value of type OrientationLockType.",
      'NotSupportedError: screen.orientation.lock() is not available on this device.',
      'héllo',
      ['text/plain'],
      "InvalidStateError: Failed to execute 'getType' on 'ClipboardItem': The clipboard has changed since it was read.",
      ['text/html', 'text/plain'],
      "NotAllowedError: Failed to execute 'write' on 'Clipboard': Type application/zip not supported on write.",
      '',
      'done'
    ])
  end

  # A custom format read back as written, its Blob's type with its "web "; data converted to `(DOMString or Blob)` — a number its string; a rejected data
  # promise a NotFoundError; a Blob whose type carries parameters taken by its essence; `write([])` writes nothing;
  # a custom format no paste event's file, nor markup — an image one, named by its kind and extension.
  it 'converts, keys and keeps what it writes as the spec says' do
    session.execute_script(<<~JS)
      window.got = [];
      const settle = (p) => p.then((v) => v, (e) => e.name);
      (async () => {
        await navigator.clipboard.write([new ClipboardItem({'web text/custom': 'c', 'text/plain': 'p'})]);
        const [custom] = await navigator.clipboard.read();
        got.push([...custom.types, (await custom.getType('web text/custom')).type]);
        got.push(RustyRacer.steps.clipboardFiles().length);
        await navigator.clipboard.write([new ClipboardItem({'text/html': 'h', 'image/svg+xml': '<svg/>', 'image/png': png()})]);
        got.push(RustyRacer.steps.clipboardFiles().map((f) => [f instanceof File, f.name, f.type, f.size]));
        const five = await new ClipboardItem({'text/plain': 5}).getType('text/plain');
        got.push([five instanceof Blob, await five.text()]);
        got.push(await settle(new ClipboardItem({'text/plain': Promise.reject(new Error('boom'))}).getType('text/plain')));
        await navigator.clipboard.write([new ClipboardItem({'text/html': new Blob(['<b>h</b>'], {type: 'text/html;charset=utf-8'})})]);
        got.push((await navigator.clipboard.read())[0].types);
        await navigator.clipboard.write([]);
        got.push((await navigator.clipboard.read())[0].types);
        got.push('done');
      })();
    JS
    expect(poll_until { session.evaluate_script("window.got.at(-1) === 'done' && window.got") }).to eq([
      ['web text/custom', 'text/plain', 'web text/custom'],
      0,
      [[true, 'image.png', 'image/png', png_bytes.size]],
      [true, '5'],
      'NotFoundError',
      ['text/html'],
      ['text/html'],
      'done'
    ])
  end

  # A page's own properties on Object.prototype are no representation of the clipboard's: one named like a type neither
  # refuses a write of that type as given twice nor answers a read of a clipboard without it.
  it 'keys what it holds apart from what a page put on Object.prototype' do
    session.execute_script(<<~JS)
      window.got = [];
      const settle = (p) => p.then((v) => v, (e) => e.name);
      (async () => {
        await navigator.clipboard.writeText('t');
        Object.prototype['text/plain'] = 'polluted';
        Object.prototype['text/html'] = 'polluted';
        got.push(await settle(navigator.clipboard.readText()));
        got.push(await settle(navigator.clipboard.write([new ClipboardItem({'text/html': 'h'})])));
        got.push((await navigator.clipboard.read())[0].types);
        got.push(await settle(navigator.clipboard.readText()));
        delete Object.prototype['text/plain'];
        delete Object.prototype['text/html'];
        got.push('done');
      })();
    JS
    expect(poll_until { session.evaluate_script("window.got.at(-1) === 'done' && window.got") }).to eq([
      't',
      nil,
      ['text/html'],
      '',
      'done'
    ])
  end

  # The system clipboard is the session's: a frame reads what its top window wrote, and the next visit what this one
  # wrote.
  it 'shares one clipboard across frames and visits' do
    session.visit('/framed')
    session.execute_script("window.done = navigator.clipboard.writeText('top').then(() => frames[0].navigator.clipboard.readText()).then((t) => { window.got = t; })")
    expect(poll_until { session.evaluate_script('window.got') }).to eq('top')
    session.visit('/')
    session.execute_script("navigator.clipboard.readText().then((t) => { window.got = t; })")
    expect(poll_until { session.evaluate_script('window.got') }).to eq('top')
  end

  # A DataError (Chrome 159, Firefox 162), where the Clipboard API has a NotAllowedError "If sanitization was attempted and was
  # not successfully completed".
  it 'refuses a PNG that does not decode, the clipboard as it was' do
    session.execute_script(<<~JS)
      navigator.clipboard.writeText('before')
        .then(() => navigator.clipboard.write([new ClipboardItem({'image/png': png([1, 2, 3])})]))
        .catch(async (e) => { window.got = [e.name, await navigator.clipboard.readText()]; });
    JS
    expect(poll_until { session.evaluate_script('window.got') }).to eq(['DataError', 'before'])
  end

  # …which a string is never: the text's NotAllowedError, as the two differ (Chrome 159 has a DataError, Firefox 162 a TypeError).
  it 'refuses a PNG given as a string' do
    session.execute_script("navigator.clipboard.write([new ClipboardItem({'image/png': 'x'})]).catch((e) => { window.got = e.name; })")
    expect(poll_until { session.evaluate_script('window.got') }).to eq('NotAllowedError')
  end

  # Chrome 159, Firefox 162. The Clipboard API compares the two nowhere: it asks the Blob's alone ("If type is not in the
  # mandatory data types or optional data types list, then reject p"), and writes it as that.
  it "refuses a Blob of another type than its representation's" do
    session.execute_script(<<~JS)
      const write = (type, blob) => navigator.clipboard.write([new ClipboardItem({[type]: new Blob(['a'], {type: blob})})]).then(() => 'ok', (e) => e.name);
      (async () => { window.got = [await write('text/plain', 'text/html'), await write('text/plain', ''), await write('text/plain;charset=utf-8', 'text/plain'), await write('text/plain', 'text/plain;charset=utf-8'), await write('web text/x', 'text/x'), await write('web text/x', 'web text/x')]; })();
    JS
    expect(poll_until { session.evaluate_script('window.got') }).to eq(%w[NotAllowedError NotAllowedError NotAllowedError ok ok ok])
  end

  # The clipboard holds one item: Chrome 159 and Firefox 162 refuse more, where the Clipboard API writes the first of them.
  it 'refuses more than one item, the clipboard as it was' do
    session.execute_script(<<~JS)
      const item = (text) => new ClipboardItem({'text/plain': text});
      navigator.clipboard.writeText('before')
        .then(() => navigator.clipboard.write([item('a'), item('b')]))
        .catch(async (e) => { window.got = [e.name, await navigator.clipboard.readText()]; });
    JS
    expect(poll_until { session.evaluate_script('window.got') }).to eq(['NotAllowedError', 'before'])
  end

  # The clipboard is the session's: another session's is its own, and a reset empties it — a binary representation
  # (an image/png Blob) kept byte for byte meanwhile.
  it 'keeps one clipboard per session, emptied as the session resets' do
    other = simulated_session(app)
    other.visit('/')
    other.driver.grant_permissions('clipboard-read')
    session.execute_script(<<~JS)
      window.done = navigator.clipboard.write([new ClipboardItem({ 'image/png': png() })]).then(() => navigator.clipboard.read())
        .then(([item]) => item.getType('image/png')).then((b) => b.arrayBuffer()).then((buf) => { window.got = Array.from(new Uint8Array(buf)); });
    JS
    expect(poll_until { session.evaluate_script('window.got') }).to eq(png_bytes)
    read = 'navigator.clipboard.read().then((items) => { window.items = items.length; })'
    other.execute_script(read)
    expect(poll_until { other.evaluate_script('window.items') }).to eq(0)
    session.reset!
    session.visit('/')
    session.driver.grant_permissions('clipboard-read')
    session.execute_script(read)
    expect(poll_until { session.evaluate_script('window.items') }).to eq(0)
  end

  # A promise the page handled fires no unhandledrejection for being given to a ClipboardItem (Chrome); a Symbol is no
  # string; two representations landing on one type are refused, not one dropped; a read item answers one promise per
  # type.
  it 'converts its data without reporting what the page handled' do
    session.execute_script(<<~JS)
      window.got = [];
      window.unhandled = [];
      window.addEventListener('unhandledrejection', (e) => unhandled.push(String(e.reason)));
      const settle = (p) => p.then((v) => v, (e) => e.name);
      (async () => {
        const p = Promise.reject(new Error('own'));
        p.catch(() => {});
        new ClipboardItem({'text/plain': p});
        await new Promise((r) => setTimeout(r, 0));
        got.push(await settle(new ClipboardItem({'text/plain': Symbol('s')}).getType('text/plain')));
        got.push(await settle(navigator.clipboard.write([new ClipboardItem({'text/html': new Blob(['x'], {type: 'text/plain'}), 'text/plain': 'P'})])));
        await navigator.clipboard.writeText('t');
        const [item] = await navigator.clipboard.read();
        got.push(item.getType('text/plain') === item.getType('text/plain'));
        got.push(unhandled);
        got.push('done');
      })();
    JS
    expect(poll_until { session.evaluate_script("window.got.at(-1) === 'done' && window.got") }).to eq([
      'TypeError', 'NotAllowedError', true, [], 'done'
    ])
  end

  it "decodes a text's bytes as UTF-8, a byte order mark left out" do
    session.execute_script(<<~JS)
      (async () => {
        const bytes = new Blob([new Uint8Array([0xEF, 0xBB, 0xBF, 0x61, 0xE3, 0x81, 0x82, 0xFF])], {type: 'text/plain'});
        await navigator.clipboard.write([new ClipboardItem({'text/plain': bytes})]);
        window.got = await navigator.clipboard.readText();
      })();
    JS
    expect(poll_until { session.evaluate_script('window.got') }).to eq("a\u3042\uFFFD")
  end
end
