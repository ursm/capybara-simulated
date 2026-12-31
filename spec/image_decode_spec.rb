# frozen_string_literal: true

require 'capybara/simulated'
require 'json'
require 'zlib'
require_relative 'support/session_teardown'

# An image's bytes decoded natively (csim_native's image_decode.rs) — formats sniffed, colours managed — and the
# natural size an `<img>` is laid out from. Each figure below is Chrome's (measured), unless it says otherwise.
RSpec.describe 'image decode' do
  wpt = File.join(__dir__, 'wpt')
  images = {
    '/avif'  => 'images/green.avif',
    '/bmp'   => 'html/canvas/element/manual/wide-gamut-canvas/resources/pattern-srgb.bmp',
    '/ico'   => 'html/canvas/element/manual/wide-gamut-canvas/resources/pattern-srgb.ico',
    '/cmyk'  => 'html/canvas/element/manual/wide-gamut-canvas/resources/Generic-CMYK-FF000000.jpg',
    '/bg'    => 'images/left-half-rectangle-50.svg',
    '/bad'   => 'images/undecodable.png',
    '/green' => 'images/green.png'
  }
  let(:app) {
    lambda {|env|
      path = env['PATH_INFO']
      next [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body>']] if path == '/'
      file = images.fetch(path)
      type = file.end_with?('.svg') ? 'image/svg+xml' : 'application/octet-stream'
      [200, {'content-type' => type}, [File.binread(File.join(wpt, file))]]
    }
  }

  # A pixel of each image drawn at its natural size, or what failed to load.
  def pixels(session, at)
    session.evaluate_async_script(<<~JS, at)
      const [done, at] = [arguments[1], arguments[0]];
      Promise.all(Object.entries(at).map(([src, [x, y]]) => new Promise(resolve => {
        const img = new Image();
        img.onload = () => {
          const c = document.createElement('canvas');
          c.width = img.naturalWidth; c.height = img.naturalHeight;
          const g = c.getContext('2d');
          g.drawImage(img, 0, 0);
          resolve([src, Array.from(g.getImageData(x, y, 1, 1).data)]);
        };
        img.onerror = () => resolve([src, 'error']);
        img.src = src;
      }))).then(r => done(Object.fromEntries(r)));
    JS
  end

  # A PNG corrupt past its header loads (Chrome: `load`, its size, nothing drawn) and is no source for a bitmap.
  it 'decodes AVIF, BMP, ICO and a CMYK JPEG, paints an SVG root background, and loads a corrupt PNG with nothing to draw' do
    s = simulated_session(app)
    s.visit '/'
    got = pixels(s, '/avif' => [0, 0], '/bmp' => [0, 0], '/ico' => [0, 0], '/cmyk' => [0, 0], '/bg' => [75, 50], '/bad' => [0, 0])
    expect(got['/avif'][0..2]).to satisfy {|(r, g, b)| r < 30 && g > 100 && b < 30 }
    expect(got['/bmp']).to eq(got['/ico'])
    # (…C 100% through the file's own Generic CMYK profile: a cyan)
    expect(got['/cmyk'][0..2]).to satisfy {|(r, g, b)| r < 64 && g > 128 && b > 192 }
    expect(got['/bg']).to eq([0, 0, 0, 128])
    expect(got['/bad']).to eq([0, 0, 0, 0])
  end

  # A damaged PNG is drawn as far as it can be read: whole where a checksum of its data is wrong or its end is missing, the
  # rows that are there where it is cut short; one whose header's checksum is wrong is no image (Chrome and Firefox both).
  # An ImageBitmap is made of it wherever its size is known (HTML: "corrupted in some fatal way such that the image
  # dimensions cannot be obtained"; Firefox, where Chrome refuses it).
  it 'draws what there is of a damaged PNG' do
    noise  = Random.new(1)
    rows   = Array.new(40) { ([0].pack('C') + Array.new(40) { [0, 255, noise.rand(256)].pack('C3') }.join) }.join
    chunk  = ->(type, data, off = 0) { [data.bytesize].pack('N') + type + data + [Zlib.crc32(type + data) ^ off].pack('N') }
    header = ->(off = 0) { "\x89PNG\r\n\x1a\n".b + chunk.('IHDR', [40, 40, 8, 2, 0, 0, 0].pack('NNC5'), off) }
    data   = Zlib.deflate(rows)
    whole  = header.() + chunk.('IDAT', data) + chunk.('IEND', '')
    files  = {
      whole:    whole,
      checksum: header.() + chunk.('IDAT', data, 1) + chunk.('IEND', ''),
      no_end:   header.() + chunk.('IDAT', data),
      cut:      whole[0, whole.bytesize / 2],
      header:   header.(1) + chunk.('IDAT', data) + chunk.('IEND', '')
    }
    s = simulated_session(app)
    s.visit '/'
    got = s.evaluate_async_script(<<~JS, files.transform_values {|bytes| [bytes].pack('m0') })
      const [files, done] = arguments;
      const shown = async (base64) => {
        const image = new Image();
        image.src = `data:image/png;base64,${base64}`;
        if (!await image.decode().then(() => true, () => false)) return 'broken';
        const g = Object.assign(document.createElement('canvas'), {width: 40, height: 40}).getContext('2d');
        g.drawImage(image, 0, 0);
        const blob = await (await fetch(image.src)).blob();
        const rows = [2, 38].map((y) => g.getImageData(5, y, 1, 1).data[1]);
        return [...rows, await createImageBitmap(blob).then((bitmap) => bitmap.width, (error) => error.name)];
      };
      (async () => {
        const got = {};
        for (const [name, base64] of Object.entries(files)) got[name] = await shown(base64);
        done(got);
      })();
    JS
    expect(got).to eq(
      'whole'    => [255, 255, 40],
      'checksum' => [255, 255, 40],
      'no_end'   => [255, 255, 40],
      'cut'      => [255, 0, 40],
      'header'   => 'broken'
    )
  end

  # An SVG with no `width` / `height` reports the default object size, one with `width="0"` loads with no area.
  it 'sizes an SVG image as Chrome does' do
    s = simulated_session(app)
    s.visit '/'
    got = s.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const svg = attrs => 'data:image/svg+xml,' + encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" ${attrs}><rect width="10" height="10"/></svg>`);
      const cases = {none: '', viewBox: 'viewBox="0 0 40 20"', w0: 'width="0" height="10"', wOnly: 'width="30"'};
      Promise.all(Object.entries(cases).map(([k, v]) => new Promise(resolve => {
        const img = new Image();
        img.onload = () => resolve([k, [img.naturalWidth, img.naturalHeight]]);
        img.onerror = () => resolve([k, 'error']);
        img.src = svg(v);
      }))).then(r => done(Object.fromEntries(r)));
    JS
    expect(got).to eq('none' => [300, 150], 'viewBox' => [300, 150], 'w0' => [0, 10], 'wOnly' => [30, 150])
  end

  # createImageBitmap's Blob decodes on the page's own thread, shrunk as it decodes where it is resized.
  it 'decodes a Blob for createImageBitmap' do
    s = simulated_session(app)
    s.visit '/'
    got = s.evaluate_async_script(<<~JS)
      const done = arguments[0];
      fetch('/bmp').then(r => r.blob()).then(b => Promise.all([createImageBitmap(b), createImageBitmap(b, {resizeWidth: 5, resizeHeight: 5})]))
        .then(([a, small]) => done([a.width, a.height, small.width, small.height]));
    JS
    expect(got).to eq([20, 20, 5, 5])
  end

  # (HTML: the dimension left out is "rounded up to the nearest integer". Chrome and Firefox both.)
  it "rounds up the dimension createImageBitmap's resize leaves out" do
    s = simulated_session(app)
    s.visit '/'
    got = s.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const source = Object.assign(document.createElement('canvas'), {width: 30, height: 20});
      const resized = (...options) => createImageBitmap(source, ...options).then(bitmap => `${bitmap.width}x${bitmap.height}`);
      Promise.all([
        resized({resizeWidth: 20}), resized({resizeWidth: 10}), resized({resizeWidth: 45}), resized({resizeHeight: 7}), resized({resizeHeight: 13}),
        resized(0, 0, 3, 7, {resizeWidth: 10})
      ]).then(done);
    JS
    expect(got).to eq(%w[20x14 10x7 45x30 11x7 20x13 10x24])
  end

  # (HTML has the user agent decide what image data a Blob is of; neither Chrome nor Firefox takes an SVG document's.)
  it "refuses createImageBitmap an SVG image's Blob, and takes the image" do
    s = simulated_session(app)
    s.visit '/'
    got = s.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const svg = '<svg xmlns="http://www.w3.org/2000/svg" width="30" height="20"/>';
      const image = new Image();
      image.src = 'data:image/svg+xml,' + encodeURIComponent(svg);
      Promise.all([
        createImageBitmap(new Blob([svg], {type: 'image/svg+xml'})).then(() => 'taken', error => error.name),
        image.decode().then(() => createImageBitmap(image)).then(bitmap => bitmap.width)
      ]).then(done);
    JS
    expect(got).to eq(['InvalidStateError', 30])
  end

  # A Display P3 image is told by its profile's primaries, not its name — the profile toDataURL writes names itself in
  # UTF-16 (ICC v4) — so a P3 canvas's PNG draws back into a P3 canvas unchanged.
  it 'reads a Display P3 profile by its primaries' do
    s = simulated_session(app)
    s.visit '/'
    got = s.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const p3 = () => { const c = document.createElement('canvas'); c.width = c.height = 1; return c.getContext('2d', {colorSpace: 'display-p3'}); };
      const src = p3();
      src.fillStyle = 'red';
      src.fillRect(0, 0, 1, 1);
      const img = new Image();
      img.onload = () => { const dst = p3(); dst.drawImage(img, 0, 0); done([Array.from(src.getImageData(0, 0, 1, 1).data), Array.from(dst.getImageData(0, 0, 1, 1).data)]); };
      img.src = src.canvas.toDataURL();
    JS
    expect(got[1]).to eq(got[0])
  end

  # A corrupt AVIF — one a mutation made the AV1 decoder panic on — is a broken image, the process alive; and
  # createImageBitmap's imageOrientation is the spec's enum, but for the "none" that was the name of its
  # "from-image", which Chrome 159 and Firefox 162 take still.
  it 'breaks on an AVIF the decoder panics on, and refuses an imageOrientation that is no member' do
    crash = File.binread(File.join(__dir__, 'fixtures/media/crash.avif'))
    s = simulated_session(->(env) {
      next [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body>']] if env['PATH_INFO'] == '/'
      [200, {'content-type' => 'image/avif'}, [crash]]
    })
    s.visit '/'
    got = s.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const img = new Image();
      img.onerror = () => createImageBitmap(new ImageData(1, 1), {imageOrientation: 'sideways'}).then(() => done(['error', 'resolved']), e => done(['error', e.name]));
      img.onload = () => done(['load']);
      img.src = '/crash.avif';
    JS
    expect(got).to eq(%w[error TypeError])
  end

  it "reads an image element's members off its current request" do
    s = simulated_session(app)
    s.visit '/'
    got = s.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const data = 'data:image/gif;base64,R0lGODlhAQABAIAAAP///wAAACH5BAEAAAAALAAAAAABAAEAAAICRAEAOw==';
      const loaded = (img) => new Promise(resolve => { img.onload = img.onerror = resolve; });
      (async () => {
        const img = new Image();
        img.src = '/green?a';
        await loaded(img);
        const first = img.currentSrc.split('/').pop();
        img.src = data;
        await loaded(img);
        const second = [img.currentSrc === data, img.naturalWidth, img.complete];
        const set = new Image();
        set.srcset = '/green?b';
        await set.decode();
        const button = document.createElement('input');
        button.type = 'image';
        button.src = '/green';
        await loaded(button);
        const text = document.createElement('input');
        text.width = 7;
        done([first, second, [set.complete, set.currentSrc.split('/').pop()], [button.width, button.height], [text.width, text.getAttribute('width')], new Image().complete]);
      })();
    JS
    # Chrome's
    expect(got).to eq(['green?a', [true, 1, true], [true, 'green?b'], [100, 50], [0, '7'], true])
  end

  it "loads a clone of an image adopted into a frame, its node document's realm's to load" do
    s = simulated_session(->(env) {
      next [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body><iframe src="/frame"></iframe>']] if env['PATH_INFO'] == '/'
      next [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body>']] if env['PATH_INFO'] == '/frame'
      [200, {'content-type' => 'image/png'}, [File.binread(File.join(__dir__, 'wpt/images/green.png'))]]
    })
    s.visit '/'
    got = s.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const loaded = (img) => new Promise(resolve => { img.onload = img.onerror = resolve; });
      (async () => {
        const image = new Image();
        image.src = '/green.png';
        await loaded(image);
        document.querySelector('iframe').contentDocument.adoptNode(image);
        const copy = image.cloneNode();
        await loaded(copy);
        done([copy.complete, copy.naturalWidth, copy.currentSrc.split('/').pop()]);
      })();
    JS
    expect(got).to eq([true, 100, 'green.png'])
  end

  it 'loads an image a fragment parse made, and none whose frame is gone' do
    s = simulated_session(->(env) {
      next [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body><iframe src="/frame"></iframe>']] if env['PATH_INFO'] == '/'
      next [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body>']] if env['PATH_INFO'] == '/frame'
      [200, {'content-type' => 'image/png'}, [File.binread(File.join(__dir__, 'wpt/images/green.png'))]]
    })
    s.visit '/'
    got = s.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const loaded = (img) => new Promise(resolve => { img.onload = img.onerror = (e) => resolve(e.type); });
      (async () => {
        const holder = document.createElement('div');
        holder.innerHTML = '<img src="/green.png?a">';
        holder.insertAdjacentHTML('beforeend', '<img src="data:,">');
        const fragment = document.createRange().createContextualFragment('<img src="/green.png?b">');
        // (…and one in a declarative shadow root's tree)
        const host = document.createElement('div');
        host.setHTMLUnsafe('<p><template shadowrootmode=open><img src="/green.png?e"></template></p>');
        const shadowed = host.firstChild.shadowRoot.firstChild;
        const parsed = await Promise.all([...holder.children, ...fragment.children, shadowed].map(loaded));
        // (…an image adopted into a frame, the frame removed, then cloned: its node document is not fully active, so it
        // asks for nothing, `complete` as it is (Chrome 159 and Firefox 162, 2026-12-28) — and a later load in this document is
        // the barrier it would have fired by)
        const frame = document.querySelector('iframe');
        const image = new Image();
        image.src = '/green.png?c';
        await loaded(image);
        frame.contentDocument.adoptNode(image);
        frame.remove();
        const copy = image.cloneNode();
        let copied = 'none';
        copy.onload = copy.onerror = (e) => { copied = e.type; };
        const barrier = new Image();
        barrier.src = '/green.png?d';
        await loaded(barrier);
        done([parsed, copied, copy.complete]);
      })();
    JS
    expect(got).to eq([%w[load error load load], 'none', true])
  end

  it 'loads an image an XML fragment parse made under a prefix' do
    s = simulated_session(->(env) {
      next [200, {'content-type' => 'application/xhtml+xml'}, ['<html xmlns="http://www.w3.org/1999/xhtml"><body/></html>']] if env['PATH_INFO'] == '/'
      [200, {'content-type' => 'image/png'}, [File.binread(File.join(__dir__, 'wpt/images/green.png'))]]
    })
    s.visit '/'
    got = s.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const holder = document.createElementNS('http://www.w3.org/1999/xhtml', 'div');
      holder.innerHTML = '<h:img xmlns:h="http://www.w3.org/1999/xhtml" src="/green.png"/>';
      const image = holder.firstChild;
      image.onload = image.onerror = (e) => done([image.localName, e.type, image.naturalWidth]);
    JS
    expect(got).to eq(['img', 'load', 100])
  end
  # `decode()` settles with the image's load itself, not through a listener: a page that replaced
  # `addEventListener` still has its decodes resolve — one whose pixels are corrupt past a good header among them, which
  # loads — and a broken image's reject. Chrome: ok, ok, EncodingError.
  it 'settles decode() by the load, whatever the page did to its events' do
    session = simulated_session(app).tap {|s| s.visit '/' }
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      EventTarget.prototype.addEventListener = () => {};
      const [good, corrupt, broken] = [new Image(), new Image(), new Image()];
      good.src = '/green';
      corrupt.src = '/bad';
      broken.src = 'data:text/plain,x';
      Promise.all([good, corrupt, broken].map((img) => img.decode().then(() => 'ok', (e) => e.name))).then(done);
    JS
    expect(got).to eq(%w[ok ok EncodingError])
  end

  # An `<img>`'s `x` / `y`: its first box's border edge, no transform applied, relative to the scrolled viewport — Chrome
  # 159 and Firefox 162, where CSSOM View says to the initial containing block's origin, the page's — read through no
  # member a page may replace.
  it "measures x and y off the image's first box in the viewport" do
    page = <<~HTML
      <!DOCTYPE html><meta charset=utf-8><body style="margin:0">
      <div style="height:50px"></div>
      <img id=a width=20 height=20 style="margin-left:30px;transform:translate(7px,9px)">
      <div style="height:2000px"></div>
      <img id=b width=20 height=20 style="display:none">
      <span style="position:relative;left:5px"><img id=c width=20 height=20></span>
    HTML
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] }).tap {|s| s.visit '/' }
    got = session.evaluate_script(<<~JS)
      (() => {
        scrollTo(0, 100);
        Element.prototype.getBoundingClientRect = () => ({left: 999, top: 999});
        const [a, b, c] = ['a', 'b', 'c'].map((id) => document.getElementById(id));
        return [a.x, a.y, b.x, b.y, c.x, c.y];
      })()
    JS
    expect(got).to eq([30, -50, 0, 0, 5, 1974])
  end
  # A decode waits on the CURRENT request: a new one started, or the source removed, rejects it (HTML `decode()`;
  # Chrome: EncodingError for each).
  it 'rejects a pending decode() when the current request changes' do
    session = simulated_session(app).tap {|s| s.visit '/' }
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const swapped = new Image(), removed = new Image();
      swapped.src = '/green?a';
      const a = swapped.decode();
      swapped.src = '/green?b';
      removed.src = '/green?c';
      const b = removed.decode();
      removed.removeAttribute('src');
      Promise.all([a, b].map((p) => p.then(() => 'ok', (e) => e.name))).then(done);
    JS
    expect(got).to eq(%w[EncodingError EncodingError])
  end
  # A `blob:` image loads from the blob the page made — a file input's preview's shape — and a revoked one, or one of a
  # scheme nothing fetches (`ftp:`), is broken: its `error` fired and its decode rejected. Chrome: the same log.
  it 'loads a blob: image from its blob, and breaks one nothing can fetch' do
    session = simulated_session(app).tap {|s| s.visit '/' }
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const png = 'iVBORw0KGgoAAAANSUhEUgAAAAIAAAADCAYAAAC56t6BAAAAEklEQVR4nGNgYGD4z8DAwMDAAAAQAAH/0XvFsQAAAABJRU5ErkJggg==';
      const bytes = Uint8Array.from(atob(png), (c) => c.charCodeAt(0));
      const blob = () => URL.createObjectURL(new Blob([bytes], {type: 'image/png'}));
      const [ok, ftp, revoked] = [new Image(), new Image(), new Image()];
      const ev = (img, name) => new Promise((r) => {
        img.onload = () => r(name + ':load:' + img.naturalWidth + 'x' + img.naturalHeight);
        img.onerror = () => r(name + ':error');
      });
      const waits = [ev(ok, 'blob'), ev(ftp, 'ftp'), ev(revoked, 'revoked')];
      ok.src = blob();
      ftp.src = 'ftp://example.com/x.png';
      const gone = blob();
      URL.revokeObjectURL(gone);
      revoked.src = gone;
      const decodes = [ok, ftp].map((i) => i.decode().then(() => 'ok', (e) => e.name));
      Promise.all([...waits, ...decodes]).then(done);
    JS
    expect(got).to eq(%w[blob:load:2x3 ftp:error revoked:error ok EncodingError])
  end
  # An image of a document with no browsing context (a DOMParser's) loads nothing — however its `src` is set — until an
  # adoption brings it into this one: then it does, inside nested shadow trees too. Chrome: no size, then `load`.
  it 'loads no image in a document with no browsing context until it is adopted into one' do
    session = simulated_session(app).tap {|s| s.visit '/' }
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const d = new DOMParser().parseFromString('<div id=h></div>', 'text/html');
      const host = d.getElementById('h');
      const inner = document.createElement('div');
      inner.attachShadow({mode: 'open'});
      host.attachShadow({mode: 'open'}).append(inner);
      const img = d.createElement('img');
      img.src = '/green';
      inner.shadowRoot.append(img);
      const before = img.naturalWidth;
      img.onload = () => done([before, img.naturalWidth]);
      document.body.append(host);
    JS
    expect(got).to eq([0, 100])
  end
  # A blob: image's URL is read after a stable state, as "update the image data" parses it: one revoked in the same task
  # is gone, one revoked after loads. And an image element is an HTML `<img>` / `<input>` or an SVG `<image>`, of a
  # document with a browsing context — a `<source>` change in a DOMParser document loads nothing, nor does an SVG `img`
  # or an HTML `image`. Chrome: the log below.
  it "reads a blob: image after a stable state, and loads only an image element of a document with a window" do
    session = simulated_session(app).tap {|s| s.visit '/' }
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const png = 'iVBORw0KGgoAAAANSUhEUgAAAAIAAAADCAYAAAC56t6BAAAAEklEQVR4nGNgYGD4z8DAwMDAAAAQAAH/0XvFsQAAAABJRU5ErkJggg==';
      const bytes = Uint8Array.from(atob(png), (c) => c.charCodeAt(0));
      const mk = () => URL.createObjectURL(new Blob([bytes], {type: 'image/png'}));
      const out = [];
      const ev = (img, name) => new Promise((r) => {
        img.onload = () => r(name + ':load');
        img.onerror = () => r(name + ':error');
        setTimeout(() => r(name + ':none'), 300);
      });
      const [same, later] = [new Image(), new Image()];
      const waits = [ev(same, 'same'), ev(later, 'later')];
      const u1 = mk();
      same.src = u1;
      out.push('sync:' + same.complete + ':' + same.naturalWidth);
      URL.revokeObjectURL(u1);
      const u2 = mk();
      later.src = u2;
      setTimeout(() => URL.revokeObjectURL(u2), 0);
      const d = new DOMParser().parseFromString('<picture><source><img></picture>', 'text/html');
      waits.push(ev(d.querySelector('img'), 'picture'));
      d.querySelector('source').srcset = 'data:image/png;base64,' + png;
      const svgImg = document.createElementNS('http://www.w3.org/2000/svg', 'img');
      waits.push(ev(svgImg, 'svgimg'));
      svgImg.setAttribute('src', 'data:image/png;base64,' + png);
      const htmlImage = document.createElement('image');
      waits.push(ev(htmlImage, 'htmlimage'));
      htmlImage.setAttribute('href', 'data:image/png;base64,' + png);
      Promise.all(waits).then((r) => done(out.concat(r)));
    JS
    expect(got).to eq(%w[sync:false:0 same:error later:load picture:none svgimg:none htmlimage:none])
  end
  # A `srcset` candidate's density divides its natural size — what `naturalWidth`, the layout and a canvas's
  # `drawImage` take: a 100x50 image at `2x` is 50x25, drawn so, its source rectangle in those coordinates. Chrome: below.
  it "corrects an image's natural size by its candidate's density" do
    session = simulated_session(app).tap {|s| s.visit '/' }
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const [a, b] = ['/green 2x', '/green 1.5x'].map((set) => {
        const img = document.createElement('img');
        img.srcset = set;
        document.body.append(img);
        return img;
      });
      const loaded = (img) => new Promise((r) => { if (img.complete) r(); else img.onload = r; });
      Promise.all([loaded(a), loaded(b)]).then(() => {
        const cv = document.createElement('canvas');
        cv.width = 200;
        cv.height = 100;
        const g = cv.getContext('2d');
        const alpha = (x, y) => g.getImageData(x, y, 1, 1).data[3];
        g.drawImage(a, 0, 0);
        const whole = [alpha(49, 24), alpha(51, 24), alpha(49, 26)];
        g.clearRect(0, 0, 200, 100);
        g.drawImage(a, 10, 5, 20, 10, 0, 0, 20, 10);
        done([[a.naturalWidth, a.naturalHeight, a.width], [b.naturalWidth, b.naturalHeight, b.width], whole, [alpha(19, 9), alpha(21, 9)]]);
      });
    JS
    expect(got).to eq([[50, 25, 50], [66, 33, 67], [255, 0, 0], [255, 0]])
  end
  # …but a `drawImage` source rectangle is in image pixels (the bitmap's, a `2x` image's 40 to 60 its middle), and an
  # image not rendered reads its bitmap's size for `width`; an image button lays out at its image's size. Chrome: below.
  it "takes a drawImage source rectangle in image pixels, and an unrendered image's width from its bitmap" do
    session = simulated_session(app).tap {|s| s.visit '/' }
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const c0 = document.createElement('canvas');
      c0.width = 100;
      c0.height = 50;
      const g0 = c0.getContext('2d');
      g0.fillStyle = 'red';
      g0.fillRect(0, 0, 50, 50);
      g0.fillStyle = 'blue';
      g0.fillRect(50, 0, 50, 50);
      const img = document.createElement('img');
      img.srcset = c0.toDataURL() + ' 2x';
      img.style.display = 'none';
      document.body.append(img);
      const button = document.createElement('input');
      button.type = 'image';
      button.src = '/green';
      document.body.append(button);
      const ready = (i) => new Promise((r) => { if (i.complete && i.naturalWidth) r(); else i.addEventListener('load', r); });
      Promise.all([ready(img), ready(button)]).then(() => {
        const cv = document.createElement('canvas');
        cv.width = 100;
        cv.height = 50;
        const g = cv.getContext('2d');
        g.drawImage(img, 40, 0, 20, 25, 0, 0, 20, 25);
        const colour = (x, y) => { const d = g.getImageData(x, y, 1, 1).data; return d[0] > 200 ? 'red' : d[2] > 200 ? 'blue' : 'none'; };
        const r = button.getBoundingClientRect();
        done([colour(5, 10), colour(15, 10), img.naturalWidth, img.width, r.width, r.height]);
      });
    JS
    expect(got).to eq(['red', 'blue', 50, 100, 100, 50])
  end

  # An image's response status is no part of whether it is an image (HTML "update the image data": an error response's
  # image is shown — Chrome, measured: `load`, 100 wide, for a 404 carrying a PNG); a body that decodes to none breaks it.
  it 'shows an image an error response carries, and breaks on one that carries none' do
    png = File.binread(File.join(__dir__, 'wpt/images/anim-gr.png'))
    s = simulated_session(lambda {|env|
      next [404, {'content-type' => 'image/png'}, [png]] if env['PATH_INFO'] == '/png404'
      next [404, {'content-type' => 'text/html'}, ['Not Found']] if env['PATH_INFO'] == '/html404'

      [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body>']]
    })
    s.visit '/'
    got = s.evaluate_async_script(<<~JS)
      const done = arguments[0];
      Promise.all(['/png404', '/html404'].map((u) => new Promise((resolve) => {
        const img = new Image();
        img.onload = () => resolve('load ' + img.naturalWidth);
        img.onerror = () => resolve('error');
        img.src = u;
      }))).then(done);
    JS
    expect(got).to eq(['load 100', 'error'])
  end

  # An image the document has loaded from a blob: URL is in its list of available images as any is, so an `<img>` of the URL
  # shows it once the URL is revoked too: HTML, and Firefox 162 throughout. Chrome 159 fires `error`, but for one whose `src`
  # was set before the revocation, which both show.
  it 'shows an image it has loaded from a blob: URL again once that is revoked' do
    session = simulated_session(app).tap {|s| s.visit '/' }
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const canvas = document.createElement('canvas');
      canvas.width = 3;
      const ev = (img) => new Promise((r) => { img.onload = () => r(img.naturalWidth); img.onerror = () => r('error'); });
      const loaded = async (blob) => {
        const img = new Image(), url = URL.createObjectURL(blob), shown = ev(img);
        img.src = url;
        await shown;
        return [url, img];
      };
      canvas.toBlob(async (blob) => {
        const [first] = await loaded(blob), before = new Image();
        before.src = first;
        URL.revokeObjectURL(first);
        const got = [await ev(before)];
        const [second, img] = await loaded(blob);
        URL.revokeObjectURL(second);
        const after = new Image();
        after.src = second;
        got.push(await ev(after));
        img.src = second;
        got.push(await ev(img));
        done(got);
      });
    JS
    expect(got).to eq([3, 3, 3])
  end

  # (…the pixels of 24 images of 1.2 MB, each its own: a page that shows other photos on every visit has other pixels)
  it 'keeps so many bytes of decoded pixels, however few images they are of' do
    browser     = Capybara::Simulated::Browser
    held_before = browser.class_variable_get(:@@image_cache)
    browser.class_variable_set :@@image_cache, Capybara::Simulated::BytesLru.new(9_600_000)
    png = lambda {|n|
      chunk = ->(type, data) { [data.bytesize].pack('N') + type + data + [Zlib.crc32(type + data)].pack('N') }
      rows  = ("\0".b + [n].pack('C') * 600) * 500
      "\x89PNG\r\n\x1a\n".b + chunk.call('IHDR', [600, 500, 8, 0, 0, 0, 0].pack('NNC5')) + chunk.call('IDAT', Zlib.deflate(rows)) + chunk.call('IEND', '')
    }
    session = simulated_session(lambda {|env|
      next [200, {'content-type' => 'image/png'}, [png.call(env['PATH_INFO'][1..].to_i)]] if env['PATH_INFO'] != '/'

      [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8>']]
    })
    session.visit '/'
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      (async () => {
        let loaded = 0;
        for (let n = 1; n <= 24; n++) {
          const img = new Image();
          img.src = '/' + n;
          await img.decode();
          loaded += img.naturalWidth === 600;
        }
        done(loaded);
      })();
    JS
    session.visit '/'
    GC.start
    held = ObjectSpace.each_object(String).count {|s| s.bytesize == 1_200_000 }
    expect([got, held]).to match([24, be_between(4, 11)])
  ensure
    browser.class_variable_set :@@image_cache, held_before
  end
end
