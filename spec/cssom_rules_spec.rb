# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# What a CSSOM rule says is what the style engine reads of it (cssom_rule.rs): a style rule's selector is the list the
# engine parses and serializes, an `@namespace` rule's prefix the identifier it reads, an `@counter-style` rule's
# descriptors the ones it keeps. Every expectation is Chrome 151's on the same markup, unless it says otherwise.
RSpec.describe 'CSSOM rules' do
  def page(css)
    html = "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><style>#{css}</style></head><body></body></html>"
    simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|s| s.visit '/' }
  end

  # A style rule written with no rule in it takes one all the same (Firefox the same, but that an inserted declaration
  # applies: CSS Nesting 1 has it do).
  it 'puts a nested rule in a style rule that has none' do
    got = page('p { color: red }').evaluate_script(<<~JS)
      (() => {
        const rule = document.styleSheets[0].cssRules[0];
        const held = rule.cssRules;
        const attempt = (f) => { try { return f(); } catch (e) { return e.name; } };
        document.body.innerHTML = '<p><i></i></p>';
        const color = (selector) => getComputedStyle(document.querySelector(selector)).color;
        return [
          attempt(() => rule.deleteRule(0)),
          attempt(() => rule.insertRule('i {}', 1)),
          attempt(() => rule.insertRule('}{')),
          attempt(() => rule.insertRule('@import "x"')),
          rule.cssText,
          rule.insertRule('& i { color: blue }'), held.length, held[0].parentRule === rule, color('i'),
          rule.insertRule('color: lime', 1), color('p'),
          (rule.deleteRule(1), rule.deleteRule(0), rule.cssText)
        ];
      })()
    JS
    expect(got).to eq([
      'IndexSizeError', 'IndexSizeError', 'SyntaxError', 'HierarchyRequestError', 'p { color: red; }',
      0, 1, true, 'rgb(0, 0, 255)',
      1, 'rgb(0, 255, 0)',
      'p { color: red; }'
    ])
  end

  # A selector the engine does not parse leaves the rule as it was; one it does is written as it serializes it — the
  # legacy pseudo-elements with two colons, an An+B canonical, a prefix of the sheet's `@namespace` (escaped as it was
  # declared) kept, an undeclared one refused.
  it 'takes a selector as the engine parses it' do
    got = page('@namespace ns\:odd url(ns); .a { color: red }').evaluate_script(<<~JS)
      (() => {
        const rule = document.styleSheets[0].cssRules[1];
        return [':first-line', 'p::FIRST-LETTER', ':gibberish', 'ns\\\\:odd|p', 'x|p', ':nth-child( odd )'].map((s) => {
          rule.selectorText = s;
          const text = rule.selectorText;
          rule.selectorText = '.a';
          return text;
        });
      })()
    JS
    expect(got).to eq(['::first-line', 'p::first-letter', '.a', 'ns\:odd|p', '.a', ':nth-child(2n+1)'])
  end

  it 'reads an @namespace prefix as an identifier' do
    got = page('@namespace ns\:odd url(ns);').evaluate_script(<<~JS)
      (() => { const rule = document.styleSheets[0].cssRules[0]; return [rule.prefix, rule.namespaceURI, rule.cssText]; })()
    JS
    expect(got).to eq(['ns:odd', 'ns', '@namespace ns\:odd url("ns");'])
  end

  # Each descriptor is an attribute, and `cssText` holds them all (Chrome orders them `system; symbols; suffix`, the
  # engine as Gecko does — the order is not specified). A write the engine refuses changes nothing: a value that does
  # not parse, another KIND of system (even one the symbols would allow), a name no counter style can have.
  it "keeps an @counter-style rule's descriptors, and refuses the writes the engine refuses" do
    got = page('@counter-style foo { system: cyclic; symbols: "*"; suffix: " " }').evaluate_script(<<~JS)
      (() => {
        const rule = document.styleSheets[0].cssRules[0];
        const out = [rule.cssText, rule.system, rule.symbols, rule.suffix, rule.prefix];
        rule.system = 'bogus';
        rule.symbols = '"a" "b"';
        rule.system = 'numeric';
        rule.name = 'none';
        rule.name = 'bar';
        return out.concat([rule.system, rule.symbols, rule.name, rule.cssText]);
      })()
    JS
    expect(got).to eq([
      '@counter-style foo { system: cyclic; suffix: " "; symbols: "*"; }', 'cyclic', '"*"', '" "', '',
      'cyclic', '"a" "b"', 'bar', '@counter-style bar { system: cyclic; suffix: " "; symbols: "a" "b"; }'
    ])
  end

  # A `::-webkit-` pseudo-element no specification defines is valid and matches nothing (Selectors 4), so its rule
  # stays and the rest of its list applies; `:-webkit-autofill` is `:autofill`'s legacy alias, and serializes as it
  # (Firefox; Chrome keeps the alias). A selector the engine does not parse makes no rule at all — Chrome drops the
  # `::-moz-selection` one, and `insertRule` refuses it.
  it 'keeps a -webkit- pseudo-element rule and drops a selector the engine refuses' do
    css = '::-webkit-scrollbar { width: 1px } input:-webkit-autofill { color: red } ::-moz-selection { color: blue } ' \
          '::-webkit-scrollbar, b { color: green }'
    got = page(css).evaluate_script(<<~JS)
      (() => {
        const sheet = document.styleSheets[0], out = [...sheet.cssRules].map((r) => r.selectorText);
        try { sheet.insertRule('::-moz-selection { color: red }', 0); out.push('inserted'); } catch (e) { out.push(e.name); }
        const b = document.body.appendChild(document.createElement('b'));
        return out.concat(getComputedStyle(b).color);
      })()
    JS
    expect(got).to eq(['::-webkit-scrollbar', 'input:autofill', '::-webkit-scrollbar, b', 'SyntaxError', 'rgb(0, 128, 0)'])
  end

  # `::highlight()` is a pseudo-element the engine parses (never styled here), so a rule naming one is inserted.
  it 'inserts a ::highlight() rule' do
    got = page('').evaluate_script(<<~JS)
      (() => { const sheet = document.styleSheets[0]; sheet.insertRule('.p::highlight(Mine) { color: red }'); return sheet.cssRules[0].selectorText; })()
    JS
    expect(got).to eq('.p::highlight(Mine)')
  end

  # A rule is the engine's own rule: an edit through it — its declarations (kept as written, not as their serialization
  # rounds them, as an element's are), its selector — restyles at once, an empty `<style>`'s sheet included, and a
  # deleted rule is detached but still reads. (Chrome: 10, 12345.671875, 12345.7px, then the selector, then detached.)
  it 'edits the engine rule in place' do
    got = page('').evaluate_script(<<~JS)
      (() => {
        const sheet = document.styleSheets[0], out = [];
        const d = document.body.appendChild(document.createElement('div'));
        d.style.display = 'inline-block';
        const width = () => d.getBoundingClientRect().width;
        sheet.insertRule('div { width: 10px }');
        const rule = sheet.cssRules[0];
        out.push(width());
        rule.style.setProperty('width', '12345.6789px');
        out.push(width(), rule.style.width);
        rule.selectorText = '#nope';
        out.push(width());
        rule.selectorText = 'div';
        out.push(sheet.cssRules[0] === rule);
        sheet.deleteRule(0);
        return out.concat(rule.parentStyleSheet, rule.cssText);
      })()
    JS
    expect(got).to eq([10, 12345.679, '12345.7px', 0, true, nil, 'div { width: 12345.7px; }'])
  end

  # Every rule the engine parses is in the rule list as its interface (Chrome: the same four).
  it 'lists the at-rules the engine parses' do
    css = '@layer a, b; @container (min-width: 1px) { p { color: red } } ' \
          '@property --x { syntax: "<length>"; inherits: false; initial-value: 0px } @page :first { margin: 1in }'
    got = page(css).evaluate_script('[...document.styleSheets[0].cssRules].map((r) => r.constructor.name)')
    expect(got).to eq(%w[CSSLayerStatementRule CSSContainerRule CSSPropertyRule CSSPageRule])
  end

  # A page rule's margin rules are named by their at-keywords, the engine's (stylo's MarginRule) — a corner too.
  it "names a page rule's margin rules" do
    got = page('@page { @top-left { content: "a" } @bottom-right-corner { color: red } }')
      .evaluate_script('[...document.styleSheets[0].cssRules[0].cssRules].map((r) => [r.constructor.name, r.name])')
    expect(got).to eq([%w[CSSMarginRule top-left], %w[CSSMarginRule bottom-right-corner]])
  end

  # Sheets of one text share the engine's parse until CSSOM reaches one, which then takes its own copy: an edit of one
  # is its alone — the other still reads and applies what it was written with (Chrome: the same).
  it 'keeps an edit of one of two sheets of the same text its alone' do
    got = page('div { width: 10px }</style><style>div { width: 10px }').evaluate_script(<<~JS)
      (() => {
        const [a, b] = document.styleSheets;
        const d = document.body.appendChild(document.createElement('div'));
        d.style.display = 'inline-block';
        a.cssRules[0].style.width = '20px';
        const one = [a.cssRules[0].cssText, b.cssRules[0].cssText, getComputedStyle(d).width];
        b.cssRules[0].style.width = '30px';
        return one.concat(a.cssRules[0].cssText, getComputedStyle(d).width);
      })()
    JS
    expect(got).to eq(['div { width: 20px; }', 'div { width: 10px; }', '10px', 'div { width: 20px; }', '30px'])
  end

  # A `<style>` obtains a new sheet whenever HTML updates its block — its `type` switched away and back, the element
  # removed and inserted again, a child added (an empty one too) — so a script's edit of the one before is gone and the
  # one before has no owner; and `@charset` is no rule `insertRule` can insert. (Chrome: the same, each value.)
  it 'makes a new sheet each time the style block is updated' do
    got = page('').evaluate_script(<<~JS)
      (() => {
        const out = [], r = document.body.appendChild(document.createElement('p'));
        const s = document.createElement('style');
        s.textContent = 'p { color: rgb(1, 0, 0) }';
        document.head.appendChild(s);
        s.sheet.cssRules[0].style.color = 'rgb(2, 0, 0)';
        s.type = 'text/plain';
        s.type = 'text/css';
        out.push(s.sheet.cssRules[0].cssText, getComputedStyle(r).color);
        s.sheet.cssRules[0].style.color = 'rgb(3, 0, 0)';
        s.remove();
        document.head.appendChild(s);
        out.push(getComputedStyle(r).color);
        const old = s.sheet;
        s.appendChild(document.createTextNode(''));
        out.push(s.sheet === old, old.ownerNode);
        try { s.sheet.insertRule('@charset "utf-8";', 0); } catch (e) { out.push(e.name); }
        return out;
      })()
    JS
    expect(got).to eq(['p { color: rgb(1, 0, 0); }', 'rgb(1, 0, 0)', 'rgb(1, 0, 0)', false, nil, 'SyntaxError'])
  end

  # …at once, for the cascade too: a `<style>` moved with its parent applies its new sheet, one re-inserted after its
  # sheet was disabled is enabled (a new sheet), and the sheet a script still holds after a text change is the old one
  # — no owner, its own rules. (Chrome: the same, each value.)
  it 'applies a renewed sheet at once and leaves the old one its rules' do
    got = page('').evaluate_script(<<~JS)
      (() => {
        const out = [];
        const wrap = document.body.appendChild(document.createElement('div'));
        const s1 = wrap.appendChild(document.createElement('style'));
        s1.textContent = '.r { color: rgb(3, 0, 0) }';
        const r = document.body.appendChild(document.createElement('p'));
        r.className = 'r';
        s1.sheet.cssRules[0].style.color = 'rgb(5, 0, 0)';
        document.body.appendChild(wrap);
        out.push(getComputedStyle(r).color);
        const s2 = document.head.appendChild(document.createElement('style'));
        s2.textContent = '.q { color: rgb(4, 0, 0) }';
        const q = document.body.appendChild(document.createElement('p'));
        q.className = 'q';
        s2.sheet.disabled = true;
        s2.remove();
        document.head.appendChild(s2);
        out.push(s2.sheet.disabled, getComputedStyle(q).color);
        const old = s2.sheet;
        s2.textContent = '.q { color: rgb(6, 0, 0) } .z { }';
        return out.concat(old.ownerNode, old.cssRules.length, s2.sheet.cssRules.length, getComputedStyle(q).color);
      })()
    JS
    expect(got).to eq(['rgb(3, 0, 0)', false, 'rgb(4, 0, 0)', nil, 1, 2, 'rgb(6, 0, 0)'])
  end

  # The sheet an owner had has no owner node from the moment it obtains another — taken out deep in a subtree, its text
  # written, an SVG `<style>` too — whether or not the owner's `sheet` is read again. Chrome 155:
  # [null, false, true, null, false, true, null].
  it 'leaves a sheet no owner node as its owner obtains another' do
    got = page('').evaluate_script(<<~JS)
      (() => {
        const out = [], SVG = 'http://www.w3.org/2000/svg';
        const wrap = document.body.appendChild(document.createElement('div'));
        const s = wrap.appendChild(document.createElement('style'));
        s.textContent = 'p {}';
        const a = s.sheet;
        wrap.remove();
        out.push(a.ownerNode);
        document.body.append(wrap);
        const b = s.sheet;
        out.push(b === a, b.ownerNode === s);
        s.firstChild.data = 'p {}';
        out.push(b.ownerNode, s.sheet === b);
        const svg = document.body.appendChild(document.createElementNS(SVG, 'svg'));
        const ss = svg.appendChild(document.createElementNS(SVG, 'g')).appendChild(document.createElementNS(SVG, 'style'));
        ss.textContent = 'p {}';
        const c = document.styleSheets[document.styleSheets.length - 1];
        out.push(c.ownerNode === ss);
        svg.remove();
        return out.concat(c.ownerNode);
      })()
    JS
    expect(got).to eq([nil, false, true, nil, false, true, nil])
  end

  # …and keeps what it had: an orphaned sheet's `title` is its owner's as it last had the sheet. A `<link>` whose `rel` is
  # set to the value it has keeps its sheet; one whose `type` changes obtains another. Chrome 155:
  # [null, "tt", "print", true, false].
  it "leaves an orphaned sheet its title, and renews a link's sheet on a type change only" do
    got = page('').evaluate_script(<<~JS)
      (() => {
        const e = document.createElement('style');
        e.media = 'print';
        e.title = 'tt';
        e.textContent = 'p {}';
        document.head.append(e);
        const old = e.sheet;
        e.firstChild.data = 'p {}';
        const l = document.head.appendChild(document.createElement('link'));
        l.rel = 'stylesheet';
        l.href = 'data:text/css,a{}';
        let sheet = l.sheet;
        l.setAttribute('rel', 'stylesheet');
        const sameRel = l.sheet === sheet;
        sheet = l.sheet;
        l.setAttribute('type', 'text/css');
        return [old.ownerNode, old.title, old.media.mediaText, sameRel, l.sheet === sheet];
      })()
    JS
    expect(got).to eq([nil, 'tt', 'print', true, false])
  end

  # A shadow tree's `<style>` taken out with its host and put back obtains a new sheet too — the edit a script made of the
  # one before gone from the cascade — and a `<style>` moved deep in a subtree declares new FontFaces whether or not a
  # script ever held its sheet. Chrome 155: [1, "rgb(0, 0, 0)", false].
  it "renews the sheets of a moved subtree's shadow trees and its fonts" do
    got = page('').evaluate_script(<<~JS)
      (() => {
        const host = document.body.appendChild(document.createElement('div'));
        const sr = host.attachShadow({ mode: 'open' });
        sr.innerHTML = '<style>span {}</style><span>s</span>';
        const ss = sr.querySelector('style');
        ss.sheet.insertRule('span { color: rgb(5, 0, 0) }', 1);
        getComputedStyle(sr.querySelector('span')).color;
        host.remove();
        document.body.append(host);
        const w = document.body.appendChild(document.createElement('div'));
        w.innerHTML = '<style>@font-face { font-family: Foo; src: url(x.woff) }</style>';
        const face = () => Array.from(document.fonts).find((f) => f.family.includes('Foo'));
        const f0 = face();
        w.remove();
        document.body.append(w);
        return [ss.sheet.cssRules.length, getComputedStyle(sr.querySelector('span')).color, face() === f0];
      })()
    JS
    expect(got).to eq([1, 'rgb(0, 0, 0)', false])
  end

  # A frame's `<style>` put into the parent's document has ONE sheet, whichever realm's code reads it: the frame's `sheet`
  # and the parent's `styleSheets` hand out the same object, its owner node the style. Chrome 155: [true, true, "fs"].
  it "hands out one sheet for an owner adopted from a frame" do
    app = lambda {|env|
      body = if env['PATH_INFO'] == '/frame'
        '<!DOCTYPE html><meta charset="utf-8"><style id=fs>p { color: rgb(0, 0, 9) }</style>'
      else
        '<!DOCTYPE html><meta charset="utf-8"><iframe id=fr src="/frame"></iframe>'
      end
      [200, {'content-type' => 'text/html'}, [body]]
    }
    s = simulated_session(app).tap {|session| session.visit '/' }
    s.within_frame('fr') { s.has_css?('style', visible: :all) }
    got = s.evaluate_script(<<~JS)
      (() => {
        const fs = document.getElementById('fr').contentDocument.getElementById('fs');
        document.head.append(fs);
        const listed = document.styleSheets[document.styleSheets.length - 1];
        const own = fs.sheet;
        return [listed === own, document.styleSheets[document.styleSheets.length - 1] === own, own.ownerNode.id];
      })()
    JS
    expect(got).to eq([true, true, 'fs'])
  end

  # A `<style>`'s block is updated by every write of its text — a splice inside it of the units already there too — so an
  # edit CSSOM made of its sheet is gone. Chrome 155: [1, "16px"].
  it "updates a style block as a splice writes the text it had" do
    got = page('').evaluate_script(<<~JS)
      (() => {
        const p = document.body.appendChild(document.createElement('p'));
        const st = document.head.appendChild(document.createElement('style'));
        st.textContent = 'p { color: rgb(1, 0, 0) }';
        st.sheet.insertRule('p { font-size: 40px }', 1);
        st.firstChild.replaceData(3, 1, st.textContent[3]);
        return [st.sheet.cssRules.length, getComputedStyle(p).fontSize];
      })()
    JS
    expect(got).to eq([1, '16px'])
  end

  # A `<link>` disabled and enabled again obtains its sheet again: a new one, without the edit a script made of the old,
  # which has no owner from the moment it was disabled. (Chrome: the same, each value.)
  it 'obtains a new sheet for a link enabled again' do
    app = lambda do |env|
      if env['PATH_INFO'] == '/a.css'
        [200, {'content-type' => 'text/css'}, ['p { color: rgb(1, 0, 0) }']]
      else
        [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><link rel="stylesheet" href="/a.css"><p>x</p>']]
      end
    end
    s = simulated_session(app).tap {|session| session.visit '/' }
    got = s.evaluate_script(<<~JS)
      (() => {
        const l = document.querySelector('link'), p = document.querySelector('p'), out = [];
        const old = l.sheet;
        old.cssRules[0].style.color = 'rgb(2, 0, 0)';
        out.push(getComputedStyle(p).color);
        l.disabled = true;
        out.push(l.sheet, old.ownerNode, getComputedStyle(p).color);
        l.disabled = false;
        return out.concat(l.sheet === old, l.sheet.cssRules[0].cssText, getComputedStyle(p).color);
      })()
    JS
    expect(got).to eq(['rgb(2, 0, 0)', nil, nil, 'rgb(0, 0, 0)', false, 'p { color: rgb(1, 0, 0); }', 'rgb(1, 0, 0)'])
  end

  # A `@keyframes` rule's keyframes, never read before, changed by appendRule / deleteRule: the list the rule reads after
  # is the engine's — one keyframe appended, not two, and the one deleted the `from` keyframe it names.
  it 'appends and deletes a keyframe of a rule whose keyframes nothing read yet' do
    got = page('@keyframes a { from { top: 0px } to { top: 1px } } @keyframes b { from { top: 0px } to { top: 1px } }').evaluate_script(<<~JS)
      (() => {
        const [a, b] = document.styleSheets[0].cssRules;
        a.appendRule('50% { top: 2px }');
        b.deleteRule('from');
        const keys = (rule) => Array.from(rule.cssRules, (k) => k.keyText);
        return [keys(a), keys(b), a.length, b[0].keyText];
      })()
    JS
    expect(got).to eq([%w[0% 100% 50%], %w[100%], 3, '100%'])
  end

  it 'keeps the list of a constructed sheet through one replacement after another, whichever is read' do
    got = page('').evaluate_script(<<~JS)
      (() => {
        const sheet = new CSSStyleSheet();
        const texts = (rules) => [...rules].map((rule) => rule.selectorText).join();
        sheet.replaceSync('a {} b {}');
        const rules = sheet.cssRules, first = rules[1];
        sheet.replaceSync('c {}');
        sheet.replaceSync('d {} e {}');
        const seen = [rules.length, rules === sheet.cssRules, texts(rules), first.selectorText, first.parentStyleSheet];
        sheet.replaceSync('f {}');
        sheet.insertRule('g {}', 1);
        seen.push(texts(rules));
        sheet.replaceSync('h {} i {}');
        sheet.deleteRule(0);
        seen.push(texts(rules), rules[0].parentStyleSheet === sheet, rules.item(1));
        sheet.replaceSync('');
        return [...seen, rules.length, rules[0] === undefined];
      })()
    JS
    expect(got).to eq([2, true, 'd,e', 'b', nil, 'f,g', 'i', true, nil, 0, true])
  end

  it "reads a frame's list through this window's member as the frame's own does" do
    got = page('body { margin: 0 }').evaluate_script(<<~JS)
      (() => {
        const frame = document.body.appendChild(document.createElement('iframe')).contentWindow;
        const sheet = new frame.CSSStyleSheet();
        sheet.replaceSync('a {}');
        const rules = sheet.cssRules;
        sheet.replaceSync('b {} i {}');
        const rule = CSSRuleList.prototype.item.call(rules, 0);
        return [rule.selectorText, rule instanceof frame.CSSStyleRule, rule === rules[0], rules.length];
      })()
    JS
    expect(got).to eq(['b', true, true, 2])
  end

  it 'lets go of the rules a constructed sheet had as it is replaced' do
    got = page('').evaluate_script(<<~JS)
      (() => {
        const sheet = new CSSStyleSheet();
        sheet.replaceSync('a { color: red }');
        const rules = sheet.cssRules, [rule] = rules;
        const before = rule.parentStyleSheet === sheet;
        sheet.replaceSync('b { color: red } i { color: red }');
        return [before, rule.parentStyleSheet, rules.length, rules[0].selectorText];
      })()
    JS
    expect(got).to eq([true, nil, 2, 'b'])
  end
end
