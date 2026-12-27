# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# The Sanitizer API (HTML "HTML sanitization"): `setHTML()`, `Document.parseHTML()`, the `sanitizer` of the methods named
# Unsafe, and Sanitizer. The markup is sanitized as it is parsed, so what an element replaced with its children, or
# removed, leaves is what the parser would have put there without it. Every figure is Chrome 159's and Firefox 162's,
# alike, but where a comment has the two apart.
RSpec.describe 'the Sanitizer API' do
  before(:all) do
    @session = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, ['<!doctype html><meta charset=utf-8><body>']] })
    @session.visit '/'
  end

  def js(expression) = @session.evaluate_script(expression)

  # What `markup` leaves in a `<div>`.
  def set(markup, options = '{}', method: 'setHTMLUnsafe', context: 'div')
    js(<<~JS)
      (() => {
        const element = document.createElement(#{context.to_json});
        element.#{method}(#{markup.to_json}, #{options});
        return element.innerHTML;
      })()
    JS
  end

  def sanitized(markup, config, **) = set(markup, "{sanitizer: #{config}}", **)

  it 'keeps what is safe by default' do
    markup = <<~HTML.delete("\n")
      <p title=t class=c onclick="1" data-x=1>a<script>1</script>b<!--c--><a href="javascript:1">c</a><a href=/x>d</a>
      <iframe></iframe><img src=x><button>e</button></p>
    HTML

    expect(set(markup, method: 'setHTML')).to eq('<p title="t">ab<a>c</a><a href="/x">d</a></p>')
    expect(set(markup, "{sanitizer: 'default'}")).to eq('<p title="t">ab<a>c</a><a href="/x">d</a></p>')
  end

  # (…where the text's table of the elements allowed has a MathML `a`)
  it 'keeps no MathML link by default' do
    expect(set('<math><mi>x</mi><a href=/x>y</a></math>', method: 'setHTML')).to eq('<math><mi>x</mi></math>')
  end

  it 'keeps nothing unsafe with the safe methods, whatever the configuration' do
    markup = '<p onclick=1 x=1><!--c--><script></script><a href="javascript:1"></a></p>'

    expect(sanitized(markup, '{}', method: 'setHTML')).to eq('<p x="1"><a></a></p>')
    expect(sanitized(markup, '{comments: true, javascriptURLs: true}', method: 'setHTML')).to eq('<p x="1"><!--c--><a></a></p>')
    expect(sanitized(markup, '{}')).to eq('<p onclick="1" x="1"><!--c--><script></script><a href="javascript:1"></a></p>')
    expect(sanitized('<a onfocusin=1 onend=1 id=i></a>', '{}', method: 'setHTML')).to eq('<a id="i"></a>')
  end

  it 'parses nothing safely into a script' do
    expect(set('x', method: 'setHTML', context: 'script')).to eq('')
    expect(set('x<b>', method: 'setHTML', context: 'style')).to eq('x<b>')
  end

  it 'makes one text of those round what it takes out' do
    expect(js(<<~JS)).to eq([1, 'abcef'])
      (() => {
        const element = document.createElement('div');
        element.setHTMLUnsafe('a<b>b</b>c<i>d</i>e<!--x-->f', {sanitizer: {replaceWithChildrenElements: ['b'], removeElements: ['i'], comments: false}});
        return [element.childNodes.length, element.textContent];
      })()
    JS
  end

  # The adoption agency algorithm and foster parenting, by the parser's own stack of open elements.
  misnested = '<b><i><u>1<p>2</b>3</i>4</u>5</p>6'
  table     = 'a<b>c<tr><td>d</table>e'

  {
    ['<b>1<p>2</b>3</p>4', "{replaceWithChildrenElements: ['b']}"]             => '1<p>23</p>4',
    ['<b>1<p>2</b>3</p>4', "{replaceWithChildrenElements: ['p']}"]             => '<b>12</b><b></b>34',
    ['<b>1<p>2</b>3</p>4', "{removeElements: ['b']}"]                          => '<p>3</p>4',
    ['<b>1<p>2</b>3</p>4', "{removeElements: ['p']}"]                          => '<b>1</b>4',
    [misnested, "{replaceWithChildrenElements: ['i']}"]                        => '<b><u>1</u></b><u></u><u></u><p><u><b>2</b>34</u>5</p>6',
    [misnested, "{replaceWithChildrenElements: ['p']}"]                        => '<b><i><u>12</u></i></b><i><u><b></b>3</u></i><u><i></i>4</u><u></u>56',
    [misnested, "{replaceWithChildrenElements: ['p', 'i', 'u']}"]              => '<b>12</b><b></b>3456',
    [misnested, "{removeElements: ['i']}"]                                     => '<b></b><u></u><p><u>4</u>5</p>6',
    [misnested, "{removeElements: ['u']}"]                                     => '<b><i></i></b><i></i><p>5</p>6',
    ["<table>#{table}", "{replaceWithChildrenElements: ['table']}"]            => 'a<b>c</b><tbody><tr><td>d</td></tr></tbody><b>e</b>',
    ["<div><table>#{table}</div>", "{replaceWithChildrenElements: ['b']}"]     => '<div>ac<table><tbody><tr><td>d</td></tr></tbody></table>e</div>',
    ["<div><table>#{table}</div>", "{removeElements: ['b']}"]                  => '<div>a<table><tbody><tr><td>d</td></tr></tbody></table></div>',
    ['q<table><div>a<p>b</table>e', "{replaceWithChildrenElements: ['div']}"]  => 'qa<p>b</p><table></table>e',
    ['x<template>a<b>c</b></template>x', "{replaceWithChildrenElements: ['template']}"] => 'xx',
    ['<template>a<b>c</b></template>x', "{replaceWithChildrenElements: ['b']}"]         => '<template>ac</template>x',
    ['<template><table>a<p>b</table></template>', "{replaceWithChildrenElements: ['table']}"]             => '<template>a<p>b</p></template>',
    ['<template><table>a</table></template>x', "{removeElements: ['table']}"]                             => '<template>a</template>x',
    ['<template><table>a<b>c</table></template>x', "{replaceWithChildrenElements: ['table', 'template']}"] => 'x'
  }.each do |(markup, config), kept|
    it "leaves of #{markup} by #{config} #{kept}" do
      expect(sanitized(markup, config)).to eq(kept)
    end
  end

  it 'associates a control with the form that is kept' do
    owners = lambda {|config|
      js(<<~JS)
        (() => {
          const element = document.createElement('div');
          element.setHTMLUnsafe('<form id=f><table><tr><td><input></form><input></table>', {sanitizer: #{config}});
          return [...element.querySelectorAll('input')].map((input) => input.form?.id ?? null);
        })()
      JS
    }

    expect(owners.call("{replaceWithChildrenElements: ['tr']}")).to eq(%w[f f])
    expect(owners.call("{replaceWithChildrenElements: ['form']}")).to eq([nil, nil])
  end

  it 'takes out the URLs that would run a script' do
    svg = '<svg><a xlink:href="javascript:1"><animate attributeName="href" to="1"></animate><set attributeName="x"></set></a></svg>'

    expect(sanitized(svg, '{}', method: 'setHTML')).to eq('<svg><a><animate to="1"></animate><set attributeName="x"></set></a></svg>')
    expect(sanitized(%(<a href=" java\tscript:1"></a><form action="x"><button formaction="JAVASCRIPT:1"></button></form>), '{javascriptURLs: false}'))
      .to eq('<a></a><form action="x"><button></button></form>')

    kept = %w[href xlink:href ylink:href xref xlink:href:x].select {|name|
      sanitized(%(<svg><set attributeName="#{name}"></set></svg>), '{}', method: 'setHTML').include?('attributeName')
    }
    expect(kept).to eq(%w[xref xlink:href:x])
  end

  it 'attaches the declarative shadow roots of what is kept' do
    shadow = lambda {|config, markup = '<p>a<template shadowrootmode=open>x<b>y</b></template>b'|
      js(<<~JS)
        (() => {
          const element = document.createElement('div');
          element.setHTMLUnsafe(#{markup.to_json}, {sanitizer: #{config}});
          return [element.innerHTML, element.querySelector('p')?.shadowRoot?.innerHTML ?? null];
        })()
      JS
    }

    expect(shadow.call("{replaceWithChildrenElements: ['b']}")).to eq(['<p>ab</p>', 'xy'])
    expect(shadow.call("{removeElements: ['template']}")).to eq(['<p>ab</p>', nil])
    expect(shadow.call("{removeAttributes: ['shadowrootmode']}")).to eq(['<p>a<template>x<b>y</b></template>b</p>', nil])
    expect(shadow.call("{removeElements: ['a']}", '<a><p><template shadowrootmode=open>s</template></a>x')).to eq(['<p>x</p>', 's'])
    expect(shadow.call("{replaceWithChildrenElements: ['p']}")).to eq(['a<template shadowrootmode="open">x<b>y</b></template>b', nil])
  end

  it 'sanitizes a whole document' do
    expect(js(<<~JS)).to eq(['<html><head><title>t</title></head><body><p>x</p></body></html>', 'about:blank', 'CSS1Compat'])
      (() => {
        const made = Document.parseHTML('<!doctype html><title>t</title><script>1</script><p onclick=1>x');
        return [made.documentElement.outerHTML, made.URL, made.compatMode];
      })()
    JS
    expect(js("Document.parseHTMLUnsafe('<title>t</title><p>x', {sanitizer: {replaceWithChildrenElements: ['body', 'head']}}).documentElement.outerHTML"))
      .to eq('<html><title>t</title><p>x</p></html>')
    expect(js("Document.parseHTMLUnsafe('<html a=1><body b=2><p>x<html c=3 d=4><body e=5 f=6>', {sanitizer: {removeAttributes: ['c', 'f']}}).documentElement.outerHTML"))
      .to eq('<html a="1" d="4"><head></head><body b="2" e="5"><p>x</p></body></html>')
    expect(js("Document.parseHTMLUnsafe('<!doctype html><p>x', {sanitizer: {removeElements: ['html']}}).childNodes.length")).to eq(1)
  end

  describe 'Sanitizer' do
    # What `change` does to a Sanitizer of `config`: whether it says it did, and its names after.
    def changed(config, change)
      js(<<~JS)
        (() => {
          const names = (list) => list?.map((item) => item.name + (item.attributes ? '[' + names(item.attributes) + ']' : '') + (item.removeAttributes?.length ? '-[' + names(item.removeAttributes) + ']' : '')).join(' ');
          const sanitizer = new Sanitizer(#{config}), answer = sanitizer.#{change}, now = sanitizer.get();
          return [answer, names(now.elements ?? now.removeElements), names(now.replaceWithChildrenElements) ?? null, names(now.attributes ?? now.removeAttributes)];
        })()
      JS
    end

    it 'refuses a configuration that contradicts itself' do
      [
        "{elements: ['p', 'p']}",
        "{elements: ['p'], removeElements: ['b']}",
        '{attributes: [], removeAttributes: []}',
        "{elements: ['p'], replaceWithChildrenElements: ['p']}",
        "{replaceWithChildrenElements: ['html']}",
        '{dataAttributes: true}',
        "{attributes: ['data-x']}",
        "{elements: [{name: 'p', attributes: ['a'], removeAttributes: ['b']}], removeAttributes: []}",
        "{elements: [{name: 'p', removeAttributes: ['b']}], attributes: ['a']}",
        "{elements: [{name: 'p', namespace: null}, {name: 'p', namespace: ''}]}",
        "'nope'",
        '5'
      ].each do |config|
        expect(js("(() => { try { new Sanitizer(#{config}); return 'none'; } catch (e) { return e.name; } })()")).to eq('TypeError'), config
      end
    end

    it 'answers its configuration, sorted' do
      expect(js("new Sanitizer({elements: ['p', {name: 'a', attributes: ['z', 'b']}, {name: 'g', namespace: ''}]}).get().elements")).to eq(
        [
          {'name' => 'g', 'namespace' => nil, 'removeAttributes' => []},
          {'name' => 'a', 'namespace' => 'http://www.w3.org/1999/xhtml', 'attributes' => [{'name' => 'b', 'namespace' => nil}, {'name' => 'z', 'namespace' => nil}]},
          {'name' => 'p', 'namespace' => 'http://www.w3.org/1999/xhtml', 'removeAttributes' => []}
        ]
      )
      expect(js('(() => { const config = new Sanitizer().get(); return [config.elements.length, config.attributes.length, config.comments, config.dataAttributes]; })()'))
        .to eq([121, 58, false, false])
    end

    it 'changes as its methods say' do
      allowing = "{elements: [{name: 'p', attributes: ['b', 'c']}], replaceWithChildrenElements: ['i'], attributes: ['a']}"
      removing = "{removeElements: ['p'], replaceWithChildrenElements: ['i'], removeAttributes: ['a']}"

      expect(changed(allowing, "allowElement('i')")).to eq([true, 'i p[b c]', '', 'a'])
      expect(changed(allowing, "allowElement({name: 'p', attributes: ['b', 'c']})")).to eq([false, 'p[b c]', 'i', 'a'])
      expect(changed(allowing, "allowAttribute('b')")).to eq([true, 'p[c]', 'i', 'a b'])
      expect(changed(allowing, "removeAttribute('b')")).to eq([true, 'p[c]', 'i', 'a'])
      expect(changed(allowing, "replaceElementWithChildren('p')")).to eq([true, '', 'i p', 'a'])
      expect(changed(allowing, "replaceElementWithChildren('html')")).to eq([false, 'p[b c]', 'i', 'a'])
      expect(changed(removing, "allowElement('p')")).to eq([true, '', 'i', 'a'])
      expect(changed(removing, "allowElement({name: 'p', attributes: []})")).to eq([false, 'p', 'i', 'a'])
      expect(changed(removing, "removeElement('i')")).to eq([true, 'i p', '', 'a'])
      expect(changed(removing, "removeAttribute('a')")).to eq([false, 'p', 'i', 'a'])
    end

    # (…Firefox's and the text's: Chrome answers false where `javascriptURLs` alone changed, takes a `dataAttributes`
    # that has no list to add to, and leaves a `data-` attribute listed beside a true one)
    it 'answers whether it changed where the browsers part as the text does' do
      expect(changed("{elements: ['p'], attributes: ['a']}", 'removeUnsafe()').first).to be(true)
      expect(changed("{removeAttributes: ['a']}", 'setDataAttributes(true)').first).to be(false)
      expect(changed("{attributes: ['a', 'data-y'], dataAttributes: false}", 'setDataAttributes(true)')).to eq([true, '', nil, 'a'])
    end

    it 'is made of one another realm made' do
      expect(js(<<~JS)).to eq('<p>x</p>')
        (() => {
          const frame = document.body.appendChild(document.createElement('iframe')), element = document.createElement('div');
          element.setHTML('<p>x<b>y</b></p>', {sanitizer: new frame.contentWindow.Sanitizer({elements: ['p']})});
          frame.remove();
          return element.innerHTML;
        })()
      JS
    end
  end
end
