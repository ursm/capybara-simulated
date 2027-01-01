# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# `<template for=name>` (HTML §4.12.3 "prepare content patching"): what it holds goes where a `<?marker name=…?>` stands, or in
# place of what is between a `<?start name=…?>` and its `<?end?>`, and it is itself in no tree. Chrome 159 has every answer
# here but where it says otherwise; Firefox 162 inserts each template as any other.
RSpec.describe 'template for' do
  def page(body, &routes)
    session = simulated_session(->(env) {
      type, text = (routes && routes.call(env['PATH_INFO'])) || ['text/html; charset=utf-8', body]
      [200, {'content-type' => type}, [text]]
    })
    session.visit '/'
    session
  end

  def html(session, selector)
    session.evaluate_script("document.querySelector(#{selector.to_json}).innerHTML")
  end

  it 'puts its contents at a marker, or in place of what is between two' do
    session = page(<<~HTML.delete("\n"))
      <!DOCTYPE html><div id=a>x<?marker name="m">y</div><div id=b>x<?start name="r"><i>wait</i><?end>y</div>
      <div id=c>x<?start name="o">all the rest<b>of it</b></div>
      <template for=m><b>M</b></template><template for=r>R</template><template for=o>O</template>
    HTML
    expect(%w[#a #b #c].map { |s| html(session, s) }).to eq(['x<b>M</b>y', 'xRy', 'xO'])
    expect(session).to have_no_css('template', visible: :all)
    expect(session.find('#b').text).to eq('xRy')
  end

  it 'stays a template where there is no marker of its name in its parent' do
    session = page('<!DOCTYPE html><div id=a><?marker name="m"></div><div id=b><template for=m>x</template></div><template for=n>y</template>')
    expect(html(session, '#a')).to eq('<?marker name="m"?>')
    expect(session.evaluate_script('[...document.querySelectorAll("template")].map((t) => t.content.textContent)')).to eq(%w[x y])
  end

  it 'patches the head from the body, and the first of two markers' do
    session = page('<!DOCTYPE html><title>t</title><?marker name="h"><body><p><?marker name="m"></p><p><?marker name="m"></p>' \
                   '<template for=h><meta id=x></template><template for=m>1</template><template for=m>2</template>')
    expect(session.evaluate_script('document.getElementById("x").parentNode.localName')).to eq('head')
    expect(session.evaluate_script('[...document.querySelectorAll("p")].map((p) => p.innerHTML)')).to eq(%w[1 2])
  end

  it 'passes over the ranges within a range for its end' do
    session = page('<!DOCTYPE html><div id=a><?start name="o">1<?start name="i">2<?end>3<?end>4</div><template for=o>O</template>')
    expect(html(session, '#a')).to eq('O4')
  end

  it 'finds a marker by the name it has now' do
    session = page(<<~HTML)
      <!DOCTYPE html><div id=a><?marker name="was"></div><div id=b><?marker name="m"></div>
      <script>
        document.getElementById('a').firstChild.setAttribute('name', 'm');
        document.getElementById('b').firstChild.data = 'name="gone"';
      </script><template for=m>M</template>
    HTML
    expect([html(session, '#a'), html(session, '#b')]).to eq(['M', '<?marker name="gone"?>'])
  end

  it 'runs its scripts where they go, its elements connected and styled there' do
    session = page(<<~HTML)
      <!DOCTYPE html><style>#a b { color: rgb(1, 2, 3) }</style>
      <script>
        var log = [];
        customElements.define('x-y', class extends HTMLElement { connectedCallback() { log.push('connected in ' + this.parentNode.id); } });
      </script>
      <div id=a><?start name="m"><x-y></x-y><?end></div>
      <template for=m><b>x</b><x-y></x-y><script>log.push(document.currentScript.previousSibling.localName, document.querySelectorAll('x-y').length)</script></template>
    HTML
    expect(session.evaluate_script('log')).to eq(['connected in a', 'connected in a', 'x-y', 1])
    expect(session.evaluate_script('getComputedStyle(document.querySelector("#a b")).color')).to eq('rgb(1, 2, 3)')
    expect(html(session, '#a')).to start_with('<b>x</b><x-y></x-y><script>')
  end

  it 'tells an observer what went and what came' do
    session = page(<<~HTML)
      <!DOCTYPE html><div id=a><?start name="m">old<?end></div>
      <script>
        var log = [];
        new MutationObserver((records) => records.forEach((r) => log.push([r.addedNodes.length, r.removedNodes.length, (r.addedNodes[0] || r.removedNodes[0]).nodeName])))
          .observe(document.getElementById('a'), {childList: true});
      </script><template for=m>new</template>
    HTML
    expect(session.evaluate_script('log')).to eq([[0, 1, '#text'], [1, 0, '#text'], [0, 1, 'start'], [0, 1, 'end']])
  end

  # (…its "template content namespace"; Chrome 159 makes HTML elements of them)
  it 'parses in the namespace of where it goes' do
    session = page('<!DOCTYPE html><svg id=s><g><?marker name="m"></g></svg><template for=m><circle r=1 /><a>t</a></template>')
    expect(session.evaluate_script('[...document.querySelectorAll("#s g *")].map((e) => [e.localName, e.namespaceURI])')).to eq([
      ['circle', 'http://www.w3.org/2000/svg'],
      ['a', 'http://www.w3.org/2000/svg']
    ])
  end

  it 'patches within the markup of innerHTML and DOMParser, and nothing of the page' do
    session = page('<!DOCTYPE html><div id=a><?marker name="m"></div><div id=b></div>')
    expect(session.evaluate_script(<<~JS)).to eq(['<p>1</p>2', '<?marker name="m"?>', 1, '<p>3</p>'])
      (() => {
        const a = document.getElementById('a'), b = document.getElementById('b');
        b.innerHTML = '<p><?marker name="m"></p><?marker name="n"><template for=m>1</template><template for=n>2</template>';
        const own = b.innerHTML;
        b.innerHTML = '<template for=m>x</template>';
        const parsed = new DOMParser().parseFromString('<p><?marker name="m"></p><template for=m>3</template>', 'text/html');
        return [own, a.innerHTML, b.querySelectorAll('template').length, parsed.body.innerHTML];
      })()
    JS
  end

  it 'patches a document a script writes to, with no window too, and one whose target a script moved on' do
    session = page('<!DOCTYPE html><div id=b></div>')
    expect(session.evaluate_script(<<~JS)).to eq(['<p>12</p>', 'N', true])
      (() => {
        const other = document.implementation.createHTMLDocument(''), moved = document.implementation.createHTMLDocument('');
        other.open();
        for (const part of ['<p><?mark', 'er name="m"></p><templ', 'ate for=m>1', '2</template>']) other.write(part);
        other.close();
        const frame = document.getElementById('b').appendChild(document.createElement('iframe')), doc = frame.contentDocument;
        doc.open();
        doc.write('<p id=t><?start name="m">old<?end></p><template for=m>');
        moved.body.append(doc.getElementById('t'));
        doc.write('<i>N</i></template>');
        doc.close();
        const i = moved.querySelector('#t > i');
        return [other.body.innerHTML, i.textContent, i.ownerDocument === moved && moved.getElementById('t').childNodes.length === 1];
      })()
    JS
  end

  # (…the parser having closed what it patches: as an insertion into it by a script does)
  it 'has a picture, a select, a fieldset, a script and a media element take what it puts in them' do
    gif = 'data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7'
    session = page(<<~HTML)
      <!DOCTYPE html>
      <script>
        var told = [];
        customElements.define('x-f', class extends HTMLElement { static formAssociated = true; formDisabledCallback(d) { told.push(d); } });
      </script>
      <picture><?marker name="p"><img id=i src="#{gif}"></picture><template for=p><source srcset="#{gif}#b"></template>
      <fieldset disabled><?marker name="f"><legend><x-f></x-f></legend></fieldset><template for=f><legend>k</legend></template>
      <select id=s><?marker name="o"><option>z</select><template for=o><option selected>b</template>
      <svg><script><?marker name="c"></script></svg><template for=c>told.push('ran')</template>
      <audio id=a><?marker name="t"></audio><template for=t><track kind=captions default srclang=en src="data:text/vtt,WEBVTT"></template>
    HTML
    session.evaluate_async_script('setTimeout(arguments[0], 50)')
    expect(session.evaluate_script("document.getElementById('i').currentSrc")).to end_with('#b')
    expect(session.evaluate_script('told')).to eq([true, 'ran'])
    expect(session.find('#s').value).to eq('b')
    expect(session.evaluate_script("document.getElementById('a').textTracks[0].mode")).to eq('showing')
    expect(session.evaluate_script(<<~JS)).to eq(['b', 1])
      (() => {
        const d = document.implementation.createHTMLDocument('');
        d.open();
        d.write('<select><option>z</option><?marker name="m"></select><template for=m><option selected>b</template>');
        d.close();
        const s = d.querySelector('select');
        return [s.value, s.selectedIndex];
      })()
    JS
  end

  # (…[select, by: a page, a document with no window, `innerHTML`])
  {
    'the last selected one of several'         => ['<select><option>a</option><?marker name="m"></select><template for=m><option selected>b<option selected>c</template>', 'c', 2],
    'one in an optgroup of the patch'          => ['<select><option>a</option><?marker name="m"></select><template for=m><optgroup><option selected>b</template>', 'b', 1],
    'one in a wrapper of the select'           => ['<select><option>a</option><div><?marker name="m"></div></select><template for=m><option selected>b</template>', 'b', 1],
    'the one shown, a patch ahead of it'       => ['<select><?marker name="m"><option>a</select><template for=m><option>b</template>', 'a', 1],
    'the patched one, over one selected after' => ['<select><?marker name="m"><option selected>a</select><template for=m><option selected>b</template>', 'b', 0],
    'a later one of a select still open'       => ['<select><?marker name="m"><option>a</option><template for=m><option selected>b</option></template><option selected>c</select>', 'c', 2],
    'the first, the selected one replaced'     => ['<select><option>a</option><?start name="m"><option selected>b</option><?end></select><template for=m><option>c</template>', 'a', 0]
  }.each do |name, (markup, value, index)|
    it "selects #{name}" do
      session = page("<!DOCTYPE html>#{markup}")
      got     = session.evaluate_script(<<~JS, markup)
        (() => {
          const d = document.implementation.createHTMLDocument('');
          d.open();
          d.write(arguments[0]);
          d.close();
          const t = document.createElement('div');
          t.innerHTML = arguments[0];
          return [document, d, t].map((r) => r.querySelector('select')).map((s) => [s.value, s.selectedIndex, s.selectedOptions.length]);
        })()
      JS
      expect(got).to eq([[value, index, 1]] * 3)
    end
  end

  it 'runs a script as its text goes in' do
    session = page(<<~HTML)
      <!DOCTYPE html><script>var log = [];</script><svg><script id=q><?marker name="m"></script></svg>
      <template for=m>log.push(document.getElementById('q') && document.getElementById('q').childNodes.length);<!--c-->log.push('after')</template>
    HTML
    expect(session.evaluate_script('log')).to eq([2])
  end

  it 'leaves the replaced content to its disconnectedCallback, which may take the target out' do
    session = page(<<~HTML)
      <!DOCTYPE html>
      <script>
        var log = [];
        customElements.define('x-g', class extends HTMLElement {
          disconnectedCallback() { log.push('gone'); document.getElementById('a').remove(); }
        });
      </script>
      <div id=a><?start name="m"><x-g></x-g><?end></div><template for=m><b>new</b></template><p id=after>after</p>
    HTML
    expect(session.evaluate_script('log')).to eq(['gone'])
    expect(session.evaluate_script('[document.getElementById("a"), document.querySelector("b"), document.getElementById("after").textContent]')).to eq([nil, nil, 'after'])
  end

  # (…HTML's "customized built-in" and "MathML text integration point" refusals, neither Chrome 159's)
  it 'stays a template where it is a customized built-in, or its marker in a MathML token element' do
    session = page(<<~HTML)
      <!DOCTYPE html><script>customElements.define('x-t', class extends HTMLTemplateElement {}, {extends: 'template'})</script>
      <p id=a><?marker name="m"></p><template is=x-t for=m>x</template><math><mi><?marker name="n"></mi></math><template for=n>y</template>
    HTML
    expect(html(session, '#a')).to eq('<?marker name="m"?>')
    expect(html(session, 'mi')).to eq('<?marker name="n"?>')
  end

  # (…HTML's text leaves the markers in, whatwg/html#13036: WPT, Chrome and WebKit take them out)
  it 'takes its markers out as the page ends within it' do
    session = page('<!DOCTYPE html><div id=a><?start name="m">old<?end></div><template for=m>new')
    expect(html(session, '#a')).to eq('new')
  end

  # (…HTML has the template inserted, whatever its `for`: whatwg/html#13075, WPT and Chrome)
  it 'patches as its `shadowrootmode` attaches no shadow root' do
    session = page('<!DOCTYPE html><div id=a><?marker name="m"><template shadowrootmode=open>s</template><template shadowrootmode=open for=m>x</template></div>')
    expect(html(session, '#a')).to eq('x')
  end

  it 'finds the first marker in the tree, one of them moved while it had no name' do
    session = page(<<~HTML)
      <!DOCTYPE html><div id=w><p><?marker name="m"></p><p><?marker name="m"></p><p><?marker name="m"></p><p>4<?marker name="m"></p></div>
      <template for=m>A</template>
      <script>var w = document.getElementById('w'), moved = w.children[2].lastChild; moved.data = '';</script>
      <template for=m>B</template>
      <script>w.append(moved); moved.data = 'name="m"';</script>
      <template for=m>C</template>
    HTML
    expect(session.evaluate_script('[...w.children].map((p) => p.textContent)')).to eq(['A', 'B', '', '4C'])
  end

  it 'finds its marker among thousands of one name, their patches holding others' do
    count   = 4000
    session = page('<!DOCTYPE html><div id=t></div>')
    started = Process.clock_gettime(Process::CLOCK_MONOTONIC)
    got     = session.evaluate_script(<<~JS, count)
      (() => {
        const t = document.getElementById('t');
        t.innerHTML = '<p><?marker name="m"></p>'.repeat(arguments[0]) + Array.from({length: arguments[0]}, (_, i) => `<template for=m>${i}<?marker name="k${i}"></template>`).join('');
        return [...t.children].every((p, i) => p.textContent === String(i));
      })()
    JS
    expect(got).to be(true)
    expect(Process.clock_gettime(Process::CLOCK_MONOTONIC) - started).to be < 2
  end

  it 'finds its marker among thousands' do
    count   = 4000
    markers = Array.new(count) { |i| "<p><?start name=\"m#{i}\">-<?end></p>" }.join
    patches = Array.new(count) { |i| "<template for=m#{count - 1 - i}>#{i}</template><template for=none#{i}></template>" }.join
    session = page("<!DOCTYPE html><main>#{markers}</main>#{patches}")
    expect(session.evaluate_script('[...document.querySelectorAll("main p")].filter((p, i, all) => p.innerHTML === String(all.length - 1 - i)).length')).to eq(count)
  end
end
