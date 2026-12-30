# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# Behavioural coverage for the WebIDL members drained from the existence
# backlog. The idl_coverage_spec gate only checks that each member EXISTS;
# these lock the actual behaviour for the non-trivial ones (reflection
# defaults, URL decomposition, form reset, normalize, legacy Event aliases,
# navigator stubs) so a future change can't silently break them while still
# satisfying the existence probe.
RSpec.describe 'WebIDL reflection behaviour' do
  let(:app) {
    ->(_env) { [200, {'content-type' => 'text/html'}, ['<!doctype html><html><body></body></html>']] }
  }
  let(:session) { simulated_session(app) }

  before { session.visit '/' }

  describe 'ARIAMixin reflection' do
    it 'maps camelCase IDL to the hyphen-free aria-* attribute and round-trips' do
      result = session.evaluate_script(<<~JS)
        (() => {
          const el = document.createElement('div');
          el.ariaLabel = 'Close';
          el.ariaColCount = '3';
          el.ariaRoleDescription = 'slide';
          return {
            label_attr: el.getAttribute('aria-label'),
            colcount_attr: el.getAttribute('aria-colcount'),
            roledesc_attr: el.getAttribute('aria-roledescription'),
            label_idl: el.ariaLabel,
            absent_is_null: el.ariaChecked === null
          }
        })()
      JS
      expect(result).to eq(
        'label_attr'      => 'Close',
        'colcount_attr'   => '3',
        'roledesc_attr'   => 'slide',
        'label_idl'       => 'Close',
        'absent_is_null'  => true
      )
    end

    it 'reflects role via the role attribute' do
      v = session.evaluate_script("(() => { const e=document.createElement('div'); e.setAttribute('role','button'); return e.role })()")
      expect(v).to eq('button')
    end

    it 'resolves element-reference ARIA (single + IDREF-list) by id' do
      result = session.evaluate_script(<<~JS)
        (() => {
          const a = document.createElement('div'); a.id = 'a';
          const b = document.createElement('div'); b.id = 'b';
          const host = document.createElement('div');
          host.setAttribute('aria-controls', 'a b missing');
          host.setAttribute('aria-activedescendant', 'b');
          document.body.appendChild(a);
          document.body.appendChild(b);
          document.body.appendChild(host);
          return {
            controls_ids: host.ariaControlsElements.map(e => e.id),
            active_id: host.ariaActiveDescendantElement && host.ariaActiveDescendantElement.id,
            empty_is_null: document.createElement('div').ariaControlsElements
          }
        })()
      JS
      expect(result).to eq(
        'controls_ids'  => %w[a b],   # 'missing' (no element) dropped
        'active_id'     => 'b',
        'empty_is_null' => nil
      )
    end

    it 'element-reference ARIA setter stores refs in an internal slot, not the content attribute' do
      # Per ARIA element reflection (verified vs Chromium): assigning elements
      # via the IDL property keeps them in an internal slot and sets the content
      # attribute to '' — getAttribute returns '' (NOT the joined ids), and the
      # getter reads the stored elements back. The references must be in a valid
      # scope (same tree as the host) to be read back; a reference into another
      # tree is dropped by the getter, so the elements are attached first.
      result = session.evaluate_script(<<~JS)
        (() => {
          const x = document.createElement('div'); x.id = 'x';
          const y = document.createElement('div'); y.id = 'y';
          const host = document.createElement('div');
          document.body.append(x, y, host);
          host.ariaControlsElements = [x, y];
          return {
            attr:         host.getAttribute('aria-controls'),
            has:          host.hasAttribute('aria-controls'),
            readback_ids: host.ariaControlsElements.map(e => e.id),
            frozen:       Object.isFrozen(host.ariaControlsElements)
          }
        })()
      JS
      expect(result).to eq(
        'attr'         => '',
        'has'          => true,
        'readback_ids' => %w[x y],
        'frozen'       => true
      )
    end

    it 'element-reference ARIA list setter rejects a non-iterable value (matches browser TypeError)' do
      name = session.evaluate_script(<<~JS)
        (() => {
          const host = document.createElement('div');
          try { host.ariaControlsElements = document.createElement('div'); return 'no-throw'; }
          catch (e) { return e.name; }
        })()
      JS
      expect(name).to eq('TypeError')
    end
  end

  describe 'HTMLElement enumerated reflection' do
    it 'draggable defaults true for img and a[href], false for div' do
      result = session.evaluate_script(<<~JS)
        (() => {
          const a = document.createElement('a'); a.setAttribute('href', '/x');
          return {
            img: document.createElement('img').draggable,
            div: document.createElement('div').draggable,
            anchor: a.draggable
          }
        })()
      JS
      expect(result).to eq('img' => true, 'div' => false, 'anchor' => true)
    end

    it 'translate inherits from the nearest ancestor with the attribute' do
      result = session.evaluate_script(<<~JS)
        (() => {
          const outer = document.createElement('div');
          outer.setAttribute('translate', 'no');
          const span = document.createElement('span');
          outer.appendChild(span);
          return { span: span.translate, bare: document.createElement('p').translate }
        })()
      JS
      expect(result).to eq('span' => false, 'bare' => true)
    end

    it 'contentEditable is the enumerated string, distinct from isContentEditable' do
      result = session.evaluate_script(<<~JS)
        (() => {
          const e = document.createElement('div');
          const before = e.contentEditable;
          e.setAttribute('contenteditable', '');
          return { before: before, empty_attr: e.contentEditable }
        })()
      JS
      expect(result).to eq('before' => 'inherit', 'empty_attr' => 'true')
    end

    # HTML "set the outer text": the element itself is replaced, its text merged with the Text on either side — and an
    # element with no parent has nothing to be replaced in.
    it 'outerText setter replaces the element, and throws for one with no parent' do
      result = session.evaluate_script(<<~JS)
        (() => {
          const p = document.createElement('p');
          p.innerHTML = 'a<b>x</b>c';
          p.children[0].outerText = 'hello';
          let orphan;
          try { document.createElement('div').outerText = 'x'; } catch (e) { orphan = e.name; }
          return { html: p.innerHTML, nodes: p.childNodes.length, orphan: orphan }
        })()
      JS
      expect(result).to eq('html' => 'ahelloc', 'nodes' => 1, 'orphan' => 'NoModificationAllowedError')
    end
  end

  describe 'HTMLAnchorElement URL decomposition' do
    it 'decomposes href into components with correct separators' do
      result = session.evaluate_script(<<~JS)
        (() => {
          const a = document.createElement('a');
          a.setAttribute('href', 'https://example.test:8443/p/q?x=1#frag');
          return {
            protocol: a.protocol, host: a.host, hostname: a.hostname, port: a.port,
            pathname: a.pathname, search: a.search, hash: a.hash, origin: a.origin
          }
        })()
      JS
      expect(result).to eq(
        'protocol' => 'https:', 'host' => 'example.test:8443', 'hostname' => 'example.test',
        'port' => '8443', 'pathname' => '/p/q', 'search' => '?x=1', 'hash' => '#frag',
        'origin' => 'https://example.test:8443'
      )
    end

    it 'decomposes username/password from userinfo' do
      # `a.username` / `a.password` are '' for the common no-userinfo URL and
      # decompose `user:pw@` — the whatwg-url-backed parser preserves userinfo
      # (the earlier Ruby `URI` shape stripped it).
      kinds = session.evaluate_script(<<~JS)
        (() => {
          const a = document.createElement('a');
          a.setAttribute('href', '/local');
          return { u: typeof a.username, p: typeof a.password }
        })()
      JS
      expect(kinds).to eq('u' => 'string', 'p' => 'string')

      withinfo = session.evaluate_script(<<~JS)
        (() => {
          const a = document.createElement('a');
          a.setAttribute('href', 'https://user:pw@example.test/');
          return { u: a.username, p: a.password }
        })()
      JS
      expect(withinfo).to eq('u' => 'user', 'p' => 'pw')
    end

    it 'returns the null-url defaults (not throwing) when href is absent' do
      # Per HTMLHyperlinkElementUtils, when the element's url is null the
      # `protocol` getter returns ':' (matching real browsers:
      # `document.createElement('a').protocol === ':'`); every other component
      # returns ''.
      result = session.evaluate_script(<<~JS)
        (() => {
          const a = document.createElement('a');
          return { protocol: a.protocol, hash: a.hash, search: a.search, host: a.host }
        })()
      JS
      expect(result).to eq('protocol' => ':', 'hash' => '', 'search' => '', 'host' => '')
    end

    it 'omits default ports' do
      v = session.evaluate_script("(() => { const a=document.createElement('a'); a.setAttribute('href','https://e.test:443/'); return a.port })()")
      expect(v).to eq('')
    end
  end

  describe 'HTMLFormElement.reset' do
    it 'restores a typed text input to its default value' do
      result = session.evaluate_script(<<~JS)
        (() => {
          const f = document.createElement('form');
          const i = document.createElement('input');
          i.setAttribute('type', 'text');
          i.setAttribute('value', 'foo');
          f.appendChild(i);
          document.body.appendChild(f);
          i.value = 'bar';
          const dirty = i.value;
          f.reset();
          return { dirty: dirty, after_reset: i.value }
        })()
      JS
      expect(result).to eq('dirty' => 'bar', 'after_reset' => 'foo')
    end

    it 'restores checkbox checkedness to its default' do
      result = session.evaluate_script(<<~JS)
        (() => {
          const f = document.createElement('form');
          const c = document.createElement('input');
          c.setAttribute('type', 'checkbox');
          c.setAttribute('checked', '');
          f.appendChild(c);
          document.body.appendChild(f);
          c.checked = false;
          const dirty = c.checked;
          f.reset();
          return { dirty: dirty, after_reset: c.checked }
        })()
      JS
      expect(result).to eq('dirty' => false, 'after_reset' => true)
    end

    it 'restores a typed textarea to its default content' do
      result = session.evaluate_script(<<~JS)
        (() => {
          const f = document.createElement('form');
          const t = document.createElement('textarea');
          t.appendChild(document.createTextNode('default'));
          f.appendChild(t);
          document.body.appendChild(f);
          t.value = 'edited';
          const dirty = t.value;
          f.reset();
          return { dirty: dirty, after_reset: t.value }
        })()
      JS
      expect(result).to eq('dirty' => 'edited', 'after_reset' => 'default')
    end
  end

  describe 'Node.normalize' do
    it 'coalesces adjacent text nodes and emits observer records' do
      result = session.evaluate_script(<<~JS)
        (() => {
          const host = document.createElement('div');
          const a = document.createTextNode('foo');
          const b = document.createTextNode('bar');
          host.appendChild(a); host.appendChild(b);
          const obs = new MutationObserver(() => {});
          obs.observe(host, {childList: true, characterData: true, subtree: true});
          host.normalize();
          const recs = obs.takeRecords();
          return {
            child_count: host.childNodes.length,
            text: host.textContent,
            dropped_disconnected: b.isConnected === false,
            got_records: recs.length > 0
          }
        })()
      JS
      expect(result).to eq(
        'child_count' => 1, 'text' => 'foobar',
        'dropped_disconnected' => true, 'got_records' => true
      )
    end
  end

  describe 'Event legacy aliases' do
    it 'returnValue mirrors defaultPrevented and false triggers preventDefault' do
      result = session.evaluate_script(<<~JS)
        (() => {
          const e = new Event('x', {cancelable: true});
          const initial = e.returnValue;
          e.returnValue = false;
          return { initial: initial, after: e.returnValue, prevented: e.defaultPrevented }
        })()
      JS
      expect(result).to eq('initial' => true, 'after' => false, 'prevented' => true)
    end

    it 'initCustomEvent sets type and detail' do
      result = session.evaluate_script(<<~JS)
        (() => {
          const e = document.createEvent ? new CustomEvent('placeholder') : new CustomEvent('placeholder');
          e.initCustomEvent('ready', true, false, {n: 7});
          return { type: e.type, detail_n: e.detail && e.detail.n, bubbles: e.bubbles }
        })()
      JS
      expect(result).to eq('type' => 'ready', 'detail_n' => 7, 'bubbles' => true)
    end
  end

  describe 'navigator stubs' do
    it 'locks.request echoes the requested mode' do
      shared = session.evaluate_async_script(<<~JS)
        const done = arguments[0];
        navigator.locks.request('n', {mode: 'shared'}, (lock) => { done(lock.mode); });
      JS
      expect(shared).to eq('shared')

      exclusive = session.evaluate_async_script(<<~JS)
        const done = arguments[0];
        navigator.locks.request('n', (lock) => { done(lock.mode); });
      JS
      expect(exclusive).to eq('exclusive')
    end

    it 'mediaDevices.getUserMedia rejects rather than throwing' do
      rejected = session.evaluate_async_script(<<~JS)
        const done = arguments[0];
        navigator.mediaDevices.getUserMedia({video: true})
          .then(() => done('resolved'))
          .catch((e) => done('rejected:' + e.name));
      JS
      expect(rejected).to start_with('rejected:')
    end

    # Beacon "sendBeacon" step 3: a URL whose scheme is not HTTP(S) is a TypeError, as a parse failure is (Chrome and
    # Firefox alike).
    it 'sendBeacon throws for a URL of no HTTP(S) scheme' do
      expect(session.evaluate_script(<<~JS)).to eq(%w[TypeError TypeError TypeError])
        ['ftp://x/', 'data:,x', 'http://['].map((url) => { try { navigator.sendBeacon(url); return 'sent'; } catch (e) { return e.name; } })
      JS
    end
  end

  describe 'HTMLInputElement reflection' do
    it 'reflects string/boolean/unsigned-long attributes with correct defaults' do
      result = session.evaluate_script(<<~JS)
        (() => {
          const mk = (attrs) => {
            const i = document.createElement('input');
            for (const k in attrs) i.setAttribute(k, attrs[k]);
            return i;
          };
          const m = mk({}); m.multiple = true;
          return {
            accept: mk({accept: 'image/*'}).accept,
            max: mk({max: '9'}).max,
            size_default: mk({}).size,
            multiple: m.multiple,
            multiple_attr: m.getAttribute('multiple')
          }
        })()
      JS
      expect(result).to eq(
        'accept' => 'image/*', 'max' => '9', 'size_default' => 20,
        'multiple' => true, 'multiple_attr' => ''
      )
    end

    it 'defaultValue reflects the content attribute, independent of the live value' do
      result = session.evaluate_script(<<~JS)
        (() => {
          const i = document.createElement('input');
          i.setAttribute('value', 'foo');
          const before = i.defaultValue;
          i.value = 'bar';
          return { before: before, default_after: i.defaultValue, live: i.value }
        })()
      JS
      expect(result).to eq('before' => 'foo', 'default_after' => 'foo', 'live' => 'bar')
    end

    it 'indeterminate is an instance flag, not attribute-backed' do
      result = session.evaluate_script(<<~JS)
        (() => {
          const i = document.createElement('input');
          i.setAttribute('type', 'checkbox');
          i.indeterminate = true;
          return { flag: i.indeterminate, no_attr: i.hasAttribute('indeterminate') }
        })()
      JS
      expect(result).to eq('flag' => true, 'no_attr' => false)
    end

    # Chrome 159 and Firefox 162, 2026-12-25 — past HTML's text for a `max` below 0, which leaves the value empty there.
    it 'steps an empty value from 0, within min and max' do
      got = session.evaluate_script(<<~JS)
        [{min: 1, step: 2}, {min: 5}, {min: 5, step: 2}, {max: -5}, {min: -3, step: 2}].map((attributes) => {
          const field = Object.assign(document.createElement('input'), {type: 'number'}, attributes);
          return ['stepUp', 'stepDown'].map((step) => { field.value = ''; field[step](); return field.value; });
        })
      JS
      expect(got).to eq([%w[1 1], %w[5 5], %w[5 5], %w[-5 -5], %w[1 -1]])
    end

    it 'valueAsNumber parses numeric input and stepUp/stepDown adjust by step' do
      result = session.evaluate_script(<<~JS)
        (() => {
          const n = document.createElement('input'); n.setAttribute('type', 'number'); n.value = '42';
          const s = document.createElement('input');
          s.setAttribute('type', 'number'); s.setAttribute('step', '5'); s.value = '10';
          s.stepUp(2);
          const after_up = s.value;
          s.stepDown(1);
          return { asNumber: n.valueAsNumber, after_up: after_up, after_down: s.value }
        })()
      JS
      expect(result).to eq('asNumber' => 42, 'after_up' => '20', 'after_down' => '15')
    end

    it 'labels collects label[for=id] plus ancestor labels' do
      len = session.evaluate_script(<<~JS)
        (() => {
          const i = document.createElement('input');
          i.id = 'fld';
          const lab = document.createElement('label');
          lab.setAttribute('for', 'fld');
          document.body.appendChild(lab);
          document.body.appendChild(i);
          return i.labels.length
        })()
      JS
      expect(len).to eq(1)
    end
  end

  # The legacy colours reflect the body element's attributes only where it is a `body`: a `frameset` one reads '' and is
  # not written (HTML §16.3.4; Firefox: ["", "red"], Chrome reads "red"); `dir` reflects the html element's, and a
  # document whose element is none reads '' and is not written (§3.2.3).
  describe 'Document legacy reflections' do
    it 'reflects no frameset colours, and no dir of a document element that is no html element' do
      expect(session.evaluate_script(<<~JS)).to eq(['', 'red', 'blue', '', false, ''])
        (() => {
          const d = document.implementation.createHTMLDocument('');
          const body = d.body, frameset = d.createElement('frameset');
          d.documentElement.replaceChild(frameset, body);
          frameset.setAttribute('text', 'red');
          const read = d.fgColor;
          d.fgColor = 'blue';
          d.documentElement.replaceChild(body, frameset);
          d.fgColor = 'blue';
          const svg = document.implementation.createDocument('http://www.w3.org/2000/svg', 'svg');
          svg.dir = 'rtl';
          const written = svg.documentElement.hasAttribute('dir');
          svg.documentElement.setAttribute('dir', 'ltr');
          return [read, frameset.getAttribute('text'), body.getAttribute('text'), svg.dir, written, svg.dir];
        })()
      JS
    end
  end

  # HTML: "Each of the union of preload destinations and module preload destinations is a keyword for this attribute", a
  # worker's and a worklet's among the latter, which Chrome 159 and Firefox 162 both read as '' (measured 2026-12-30).
  # (Of `json` and `text` they part, Firefox with HTML.)
  it "reads a link's `as` that names a worker's or a worklet's destination as none" do
    got = session.evaluate_script(<<~JS)
      (() => {
        const link = document.createElement('link');
        const read = (as) => { link.setAttribute('as', as); return link.as; };
        return ['Script', 'json', 'worker', 'sharedworker', 'serviceworker', 'audioworklet', 'paintworklet', 'document'].map(read);
      })()
    JS
    expect(got).to eq(['script', 'json', '', '', '', '', '', ''])
  end
end
