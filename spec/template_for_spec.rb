# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# `<template for=name>` (HTML §4.12.3 "prepare content patching"): what it holds goes where a `<?marker name=…?>` stands, or in
# place of what is between a `<?start name=…?>` and its `<?end?>`, and it is itself in no tree. Chrome 159 has every answer
# here but one, as it says; Firefox 162 inserts each template as any other.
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

  it 'finds its marker among thousands' do
    count   = 4000
    markers = Array.new(count) { |i| "<p><?start name=\"m#{i}\">-<?end></p>" }.join
    patches = Array.new(count) { |i| "<template for=m#{count - 1 - i}>#{i}</template><template for=none#{i}></template>" }.join
    session = page("<!DOCTYPE html><main>#{markers}</main>#{patches}")
    expect(session.evaluate_script('[...document.querySelectorAll("main p")].filter((p, i, all) => p.innerHTML === String(all.length - 1 - i)).length')).to eq(count)
  end
end
