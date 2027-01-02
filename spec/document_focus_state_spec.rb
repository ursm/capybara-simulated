# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# The document's focused and hovered elements are internal state, not properties a page can name: an `<img name>` is a
# named property of the document (HTML §3.1.6), and one named after the slot the focus lives in answered for it — before
# the first focus, `document.activeElement` was the IMG. It is the body, as in any browser.
RSpec.describe 'document focus state' do
  it 'is not answered by a named element' do
    app = ->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><body><img name="_activeElement"><img name="_hoverElement">']] }
    s = simulated_session(app)
    s.visit '/'
    expect(s.evaluate_script('document.activeElement.tagName')).to eq('BODY')
    expect(s.evaluate_script('document.querySelectorAll(":hover").length')).to eq(0)
  end

  # A window of a browsing context group of its own (`rel=noopener`) a click opened has the system focus: gone, it is back in
  # the page, this test's or, after a reset, the next one's.
  it 'is the page’s again once the window that took it is gone' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><a href=/ target=_blank rel=noopener>link</a>']] })
    focused = -> { s.evaluate_script('document.hasFocus()') }
    s.visit '/'
    window = s.window_opened_by { s.click_link('link') }
    expect(focused.()).to be(false)
    window.close
    expect(focused.()).to be(true)
    s.window_opened_by { s.click_link('link') }
    s.reset!
    s.visit '/'
    expect(focused.()).to be(true)
  end

  # …as is one a Tab took out of the page, to the browser's controls.
  it 'is the next page’s again once a Tab has left the last one' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><input id=a>']] })
    s.visit '/'
    2.times { s.send_keys(:tab) }
    expect(s.evaluate_script('document.hasFocus()')).to be(false)
    s.reset!
    s.visit '/'
    expect(s.evaluate_script('document.hasFocus()')).to be(true)
  end

  # The focused element leaves the document's focus whichever way it leaves the document — a replacement, `innerHTML`,
  # `textContent`, `outerHTML` as much as a removal — and one in a shadow tree with its host: it had stayed `:focus`
  # (Chrome 155: every line `true/false`, and `false/false`).
  it 'is let go by an element that leaves the document any way' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><body>']] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const out = [];
        for (const how of ['innerHTML', 'textContent', 'replaceChildren', 'outerHTML', 'replaceWith', 'remove']) {
          const d = document.body.appendChild(document.createElement('div'));
          const i = d.appendChild(document.createElement('input'));
          i.focus();
          if (how === 'innerHTML') d.innerHTML = '';
          else if (how === 'textContent') d.textContent = '';
          else if (how === 'replaceChildren') d.replaceChildren();
          else if (how === 'outerHTML') i.outerHTML = '<b></b>';
          else if (how === 'replaceWith') i.replaceWith(document.createElement('b'));
          else i.remove();
          out.push(how + ':' + (document.activeElement === document.body) + '/' + i.matches(':focus'));
          d.remove();
        }
        const h = document.body.appendChild(document.createElement('div'));
        const si = h.attachShadow({mode: 'open'}).appendChild(document.createElement('input'));
        si.focus();
        document.body.innerHTML = '';
        out.push('shadow:' + si.matches(':focus') + '/' + h.matches(':focus'));
        return out;
      })()
    JS
    expect(got).to eq(%w[innerHTML textContent replaceChildren outerHTML replaceWith remove].map {|how| "#{how}:true/false" } + ['shadow:false/false'])
  end

  # DocumentOrShadowRoot's activeElement (HTML §6.6.4): the focused element retargeted against the root, none where that
  # is in another tree, and — nothing focused — a document's body element, else none of an `<html>` document (Chrome 159 and
  # Firefox 162 both, over the spec's step, "If candidate has a document element, return that document element") and the
  # root of another (the step, and Firefox; Chrome none).
  it 'retargets the focus against the root, and falls back to the body, then to a root that is no html element' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><body>']] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const outer = document.body.appendChild(document.createElement('div'));
        const outerRoot = outer.attachShadow({mode: 'open'});
        const inner = outerRoot.appendChild(document.createElement('div'));
        const innerRoot = inner.attachShadow({mode: 'open'});
        const input = innerRoot.appendChild(document.createElement('input'));
        const other = document.body.appendChild(document.createElement('div')).attachShadow({mode: 'open'});
        input.focus();
        const out = [document.activeElement === outer, outerRoot.activeElement === inner, innerRoot.activeElement === input,
                     other.activeElement];
        input.blur();
        out.push(document.activeElement === document.body, outerRoot.activeElement);
        document.body.remove();
        out.push(document.activeElement);
        const parsed = new DOMParser().parseFromString('<p>', 'text/html');
        out.push(parsed.activeElement === parsed.body);
        const svg = new DOMParser().parseFromString('<svg xmlns="http://www.w3.org/2000/svg"/>', 'image/svg+xml');
        out.push(svg.activeElement === svg.documentElement);
        return out;
      })()
    JS
    expect(got).to eq([true, true, true, nil, true, nil, nil, true, true])
  end

  # blur() on a delegatesFocus host unfocuses what it delegated to — one nested in another such host's shadow tree too,
  # whose own tree sees it focused (Chrome 155: `afterInnerBlur:false`); asked of the document, which sees the OUTER
  # host, it kept the focus.
  it 'blurs through a delegatesFocus host nested in another' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><body>']] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const outer = document.body.appendChild(document.createElement('div'));
        const outerRoot = outer.attachShadow({mode: 'open', delegatesFocus: true});
        const inner = outerRoot.appendChild(document.createElement('div'));
        const input = inner.attachShadow({mode: 'open', delegatesFocus: true}).appendChild(document.createElement('input'));
        input.focus();
        const before = input.matches(':focus');
        inner.blur();
        return [before, input.matches(':focus'), document.activeElement === document.body];
      })()
    JS
    expect(got).to eq([true, false, true])
  end

  # The focus ring is the state of the realm whose tree the focused element is in: a button a frame made, adopted into
  # the page and clicked, matches the page's `:focus-visible` as one the page made does — not at all (a pointer onto a
  # non-text control shows no ring) — where the click wrote the frame's ring and the page's stayed shown.
  it 'shows the focus ring of the realm whose tree the focused element is in' do
    page = '<!DOCTYPE html><meta charset=utf-8><body><iframe srcdoc="<button>f</button>"></iframe>'
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] })
    s.visit '/'
    s.execute_script(<<~JS)
      const made = document.querySelector('iframe').contentDocument.createElement('button');
      made.id = 'adopted';
      made.textContent = 'a';
      document.body.appendChild(document.adoptNode(made));
    JS
    s.find(:css, '#adopted').click
    expect(s.evaluate_script("[document.activeElement.id, document.activeElement.matches(':focus'), document.activeElement.matches(':focus-visible')]"))
      .to eq(['adopted', true, false])
  end

  # A document has focus where it is on the focus chain (HTML "has focus steps"): the page's, and a frame's only while
  # the focus is in it — Chrome 156, measured 2026-10-29: `[true,false,true,true,"iframe",true,false]`.
  it 'is had by a frame only while the focus is in it' do
    s = simulated_session(lambda {|_env|
      [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><input id=t><iframe srcdoc="<input id=i>"></iframe>']]
    })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const f = frames[0];
        const r = [document.hasFocus(), f.document.hasFocus()];
        f.document.getElementById('i').focus();
        r.push(document.hasFocus(), f.document.hasFocus(), document.activeElement.localName);
        document.getElementById('t').focus();
        r.push(document.hasFocus(), f.document.hasFocus());
        return r;
      })()
    JS
    expect(got).to eq([true, false, true, true, 'iframe', true, false])
  end

  # …on as the frame navigates, its container its parent's focused area still (Chrome 156: `[true, true]`); its parent's
  # where its container leaves, the frame's own focused area the viewport (HTML "focus fixup"); into a frame whose
  # content a click lands on, focusable or not (Chrome: `[true, true]`); and away from the page while a window it opened
  # holds it — the focusing steps run for that window's document — back once that one closes (headless Chrome gives a
  # popup no system focus at all: `[true, false]` before and after its focus(), `true` after the close).
  context 'with frames and windows' do
    let(:session) do
      simulated_session(lambda {|env|
        body = case env['PATH_INFO']
               when '/' then '<input id=t><iframe id=f src="/a"></iframe>'
               when '/a' then '<input id=i><div id=d>d</div><iframe id=g srcdoc="<input id=j>"></iframe>'
               else env['PATH_INFO']
               end
        [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8>#{body}"]]
      })
    end

    before { session.visit '/' }

    def has_focus = session.evaluate_script('[document.hasFocus(), frames[0]?.document.hasFocus() ?? null]')

    it 'stays in a frame that navigates' do
      session.execute_script('frames[0].document.getElementById("i").focus(); frames[0].location.href = "/b"')
      session.within_frame(0) { expect(session).to have_text('/b') }
      expect(has_focus).to eq([true, true])
    end

    it "goes to a removed frame's parent" do
      session.execute_script('frames[0].frames[0].document.getElementById("j").focus()')
      expect(session.evaluate_script('frames[0].frames[0].document.hasFocus()')).to be(true)
      session.execute_script('frames[0].document.getElementById("g").remove()')
      expect(has_focus).to eq([true, true])
    end

    # (…and back into a frame whose document's focused element it is still, the focus gone to a sibling frame since —
    # Chrome: `[true, true, true, false]`)
    it 'comes back to a focused element of a frame it left' do
      session.execute_script(<<~JS)
        const c = document.body.appendChild(document.createElement('iframe'));
        c.srcdoc = '<input id=k>';
      JS
      session.within_frame(1) { expect(session).to have_css('#k') }
      session.execute_script(<<~JS)
        window.j = frames[0].frames[0].document.getElementById('j');
        j.focus();
        frames[1].document.getElementById('k').focus();
        j.focus();
      JS
      got = session.evaluate_script('[document, frames[0].document, frames[0].frames[0].document, frames[1].document].map((d) => d.hasFocus())')
      expect(got).to eq([true, true, true, false])
    end

    it "goes into a frame a click lands in, on content that isn't focusable" do
      session.within_frame(0) { session.find('#d').click }
      expect(has_focus).to eq([true, true])
      session.find('#t').click
      expect(has_focus).to eq([true, false])
    end

    # (…a script's `focus()` of the pop-up's element leaving the system focus with the page, as Firefox has it, and its
    # `window.focus()` moving it)
    it 'leaves the page for a window it opened, and comes back as that one closes' do
      session.execute_script('window.w = open(""); w.document.body.innerHTML = "<input id=p>"; w.document.getElementById("p").focus()')
      expect(session.evaluate_script('[document.hasFocus(), w.document.hasFocus(), w.document.activeElement.id]')).to eq([true, false, 'p'])
      session.execute_script('w.focus()')
      expect(session.evaluate_script('[document.hasFocus(), w.document.hasFocus()]')).to eq([false, true])
      session.execute_script('w.close()')
      expect(session.evaluate_script('document.hasFocus()')).to be(true)
    end

    # (…the element focused in the window left blurred, ahead of its Window, its document's active element still and `:focus`
    # no more, and focused again as the window comes back: Chrome 159 and Firefox 162, 2026-12-28)
    it "blurs a window's focused element as the system focus leaves it" do
      session.find('#t').send_keys('x')
      session.execute_script(<<~'JS')
        window.log = [];
        const heard = (at) => (e) => log.push([at, e.type, e.relatedTarget === undefined ? '' : String(e.relatedTarget), document.hasFocus()].filter((v) => v !== '').join(' '));
        for (const type of ['change', 'blur', 'focusout', 'focus', 'focusin']) t.addEventListener(type, heard('t'));
        for (const type of ['blur', 'focus']) addEventListener(type, (e) => { if (e.target === window) heard('win')(e); });
        window.w = open('');
        w.focus();
      JS
      state = '[document.activeElement.id, document.querySelectorAll(":focus").length]'
      expect(session.evaluate_script('log.splice(0)')).to eq(['t change false', 't blur null false', 't focusout null false', 'win blur null false'])
      expect(session.evaluate_script(state)).to eq(['t', 0])
      session.execute_script('w.close()')
      expect(session.evaluate_script('log')).to eq(['win focus null true', 't focus null true', 't focusin null true'])
      expect(session.evaluate_script(state)).to eq(['t', 1])
    end

    # (…a pop-up's as it closes, before the page has the focus back)
    it "blurs a pop-up's focused element as it closes" do
      session.execute_script(<<~'JS')
        window.log = [];
        window.w = open('');
        w.document.body.innerHTML = '<input id=p>';
        const p = w.document.getElementById('p');
        w.focus();
        p.focus();
        for (const type of ['blur', 'focusout']) p.addEventListener(type, () => log.push('p ' + type));
        w.addEventListener('blur', (e) => { if (e.target === w) log.push('w blur'); });
        addEventListener('focus', (e) => { if (e.target === window) log.push('win focus'); });
        w.close();
      JS
      expect(session.evaluate_script('log')).to eq(['p blur', 'p focusout', 'w blur', 'win focus'])
    end

    # (…an element of its own keeping it, one in a frame of it not: Chrome 159 and Firefox 162, 2026-12-28)
    it "comes to a window's own document as a script focuses the window" do
      session.execute_script('window.w = open(""); w.document.body.innerHTML = "<input id=p><iframe id=q></iframe>"; w.frames[0].document.body.innerHTML = "<input id=r>"')
      active = 'w.document.activeElement.id || w.document.activeElement.nodeName'
      session.execute_script('w.frames[0].document.getElementById("r").focus()')
      expect(session.evaluate_script(active)).to eq('q')
      session.execute_script('w.focus()')
      expect(session.evaluate_script(active)).to eq('BODY')
      expect(session.evaluate_script(active.gsub('w.document', 'w.frames[0].document'))).to eq('BODY')
      session.execute_script('w.document.getElementById("p").focus(); window.focus(); w.focus()')
      expect(session.evaluate_script(active)).to eq('p')
    end
  end
end
