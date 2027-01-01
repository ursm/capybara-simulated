# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# Typing, Enter and Shift+Enter in an editing host are the engine's (editing_insert.rs): text at the caret — the
# placeholder `<br>` of an empty line giving way to it — the white space it brings together rebalanced as the line shows
# it, a `<br>` (a second where it ends its block), and the caret's block split in two. Every expectation is Chrome's.
RSpec.describe 'inserting in an editing host' do
  let(:session) {
    simulated_session(lambda {|_env|
      [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><div id=e contenteditable style="width:300px;font:16px monospace"></div>']]
    }).tap {|s| s.visit '/' }
  }

  # …the innerHTML the keys leave, and where the caret is — the caret first at the node `at` (a script expression over
  # `e`, the host) and `offset`.
  def typed(html, at, offset, *keys)
    session.execute_script(<<~JS)
      const e = document.getElementById('e');
      e.innerHTML = #{html.to_json};
      e.focus();
      getSelection().collapse(#{at}, #{offset});
    JS
    keys.each {|key| session.find(:css, '#e').send_keys(key) }
    session.evaluate_script(<<~JS)
      (() => {
        const g = getSelection(), n = g.focusNode;
        return [document.getElementById('e').innerHTML, (n.nodeType === 3 ? n.data : n.nodeName) + '@' + g.focusOffset];
      })()
    JS
  end

  it 'types text where the line shows it, into the empty line a placeholder holds' do
    expect([
      typed('<p><br></p>', 'e.firstChild', 0, 'x'),
      typed('<p><b><br></b></p>', "e.querySelector('b')", 0, 'x'),
      typed('ab<br>', 'e', 2, 'x'),
      typed('abcd', 'e.firstChild', 1, %i[shift right], %i[shift right], 'x'),
      typed('<p>aa</p><p>bb</p>', 'e.firstChild.firstChild', 1, %i[shift down], 'x')
    ]).to eq([
      %w[<p>x</p> x@1], %w[<p><b>x</b></p> x@1], %w[abx<br> abx@3], %w[axd axd@2], %w[<p>axb</p> axb@2]
    ])
  end

  it 'rebalances the white space typed as the line shows it' do
    spaces = ->(html, at, offset, key) { typed(html, at, offset, key).first }
    expect([
      spaces.call('ab', 'e.firstChild', 2, :space),
      spaces.call('ab', 'e.firstChild', 1, :space),
      spaces.call('ab', 'e.firstChild', 0, :space),
      spaces.call('a b', 'e.firstChild', 1, :space),
      spaces.call('a&nbsp; b', 'e.firstChild', 2, 'x'),
      spaces.call('ab&nbsp;&nbsp;', 'e.firstChild', 4, 'c'),
      spaces.call('<p><br></p>', 'e.firstChild', 0, :space),
      spaces.call('<pre>ab</pre>', 'e.firstChild.firstChild', 2, :space)
    ]).to eq(['ab&nbsp;', 'a b', '&nbsp;ab', 'a&nbsp; b', 'a x b', 'ab&nbsp; c', '<p>&nbsp;</p>', '<pre>ab </pre>'])
  end

  it 'breaks a line, a second `<br>` where it ends its block' do
    expect([
      typed('abcd', 'e.firstChild', 2, %i[shift enter]),
      typed('abcd', 'e.firstChild', 4, %i[shift enter]),
      typed('<p>abcd</p>', 'e.firstChild.firstChild', 4, %i[shift enter]),
      typed('<p>ab cd</p>', 'e.firstChild.firstChild', 2, %i[shift enter]),
      typed('<pre>ab</pre>', 'e.firstChild.firstChild', 1, :enter),
      typed('<table><tbody><tr><td>ab</td></tr></tbody></table>', "e.querySelector('td').firstChild", 1, :enter).first
    ]).to eq([
      ['ab<br>cd', 'cd@0'], ['abcd<br><br>', 'DIV@2'], ['<p>abcd<br><br></p>', 'P@2'], ['<p>ab<br>&nbsp;cd</p>', "\u00A0cd@0"],
      ['<pre>a<br>b</pre>', 'b@0'], '<table><tbody><tr><td>a<br>b</td></tr></tbody></table>'
    ])
  end

  # (…its `id` the first half's alone: Firefox and the execCommand draft, where Chrome gives both it)
  it 'splits the block at the caret, the inline elements around it too, attributes and all' do
    expect([
      typed('<p>abcd</p>', 'e.firstChild.firstChild', 2, :enter),
      typed('<p>abcd</p>', 'e.firstChild.firstChild', 4, :enter),
      typed('<p>abcd</p>', 'e.firstChild.firstChild', 0, :enter),
      typed('<p><b>abcd</b></p>', "e.querySelector('b').firstChild", 2, :enter),
      typed('<p><b>abcd</b></p>', "e.querySelector('b').firstChild", 4, :enter),
      typed('<p id="x" class="y">abcd</p>', 'e.firstChild.firstChild', 2, :enter).first,
      typed('<h1>ab</h1>', 'e.firstChild.firstChild', 2, :enter),
      typed('<h1>ab</h1>', 'e.firstChild.firstChild', 1, :enter).first,
      typed('<p>ab cd</p>', 'e.firstChild.firstChild', 3, :enter).first,
      typed('<p>aa</p><p>bb</p>', 'e.firstChild.firstChild', 1, %i[shift down], :enter)
    ]).to eq([
      ['<p>ab</p><p>cd</p>', 'cd@0'], ['<p>abcd</p><p><br></p>', 'P@0'], ['<p><br></p><p>abcd</p>', 'abcd@0'],
      ['<p><b>ab</b></p><p><b>cd</b></p>', 'cd@0'], ['<p><b>abcd</b></p><p><b><br></b></p>', 'B@0'],
      '<p id="x" class="y">ab</p><p class="y">cd</p>', ['<h1>ab</h1><div><br></div>', 'DIV@0'], '<h1>a</h1><h1>b</h1>',
      '<p>ab&nbsp;</p><p>cd</p>', ['<p>a</p><p>b</p>', 'b@0']
    ])
  end

  # (…the text before the caret in a paragraph of its own too: Firefox and the draft, where Chrome leaves it the host's)
  it "breaks the host's own line into two `<div>`s, and takes an empty list item out of its list" do
    expect([
      typed('abcd', 'e.firstChild', 2, :enter),
      typed('ab', 'e.firstChild', 0, :enter),
      typed('ab', 'e.firstChild', 2, :enter),
      typed('ab<br>cd', 'e.firstChild', 1, :enter),
      typed('a<b>bc</b>d', "e.querySelector('b').firstChild", 1, :enter),
      typed('<ul><li>ab</li></ul>', "e.querySelector('li').firstChild", 2, :enter),
      typed('<ul><li>a</li><li><br></li><li>c</li></ul>', "e.querySelectorAll('li')[1]", 0, :enter),
      typed('<ul><li>a<ul><li><br></li></ul></li></ul>', "e.querySelectorAll('li')[1]", 0, :enter)
    ]).to eq([
      ['<div>ab</div><div>cd</div>', 'cd@0'], ['<div><br></div><div>ab</div>', 'ab@0'], ['<div>ab</div><div><br></div>', 'DIV@0'],
      ['<div>a</div><div>b<br>cd</div>', 'b@0'], ['<div>a<b>b</b></div><div><b>c</b>d</div>', 'c@0'],
      ['<ul><li>ab</li><li><br></li></ul>', 'LI@0'], ['<ul><li>a</li></ul><div><br></div><ul><li>c</li></ul>', 'DIV@0'], ['<ul><li>a</li><li><br></li></ul>', 'LI@0']
    ])
  end

  it 'keeps out of a link at its edge, out of a non-editable island, and in the list a list host is' do
    expect([
      typed('<a href="#">link</a>', 'e.firstChild.firstChild', 4, 'x').first,
      typed('<p><a href="#">link</a></p>', "e.querySelector('a').firstChild", 4, :enter, 'Z').first,
      typed('<p><a href="#">link</a></p>', "e.querySelector('a').firstChild", 2, :enter, 'Z').first,
      typed('a<span contenteditable="false">XY</span>b', 'e.childNodes[1].firstChild', 1, :enter, 'Z').first,
      typed('<p><span contenteditable="false">X</span></p>', 'e.firstChild', 0, :enter, 'Z').first,
      typed('<ul><li>a<ul><li><br></li></ul>b</li></ul>', "e.querySelectorAll('li')[1]", 0, :enter, 'Z').first,
      typed('<ol><li>a<ol><li><br></li><li>c</li></ol></li></ol>', "e.querySelectorAll('li')[1]", 0, :enter, 'Z').first,
      typed('<ul><li><p>ab</p></li></ul>', "e.querySelector('p').firstChild", 2, :enter, 'Z').first,
      typed('<ul><li><p><br></p></li></ul>', "e.querySelector('p')", 0, :enter, 'Z').first
    ]).to eq([
      '<a href="#">link</a>x', '<p><a href="#">link</a></p><p>Z</p>', '<p><a href="#">li</a></p><p>Z<a href="#">nk</a></p>',
      'a<span contenteditable="false">XY</span>b', '<p><br></p><p>Z<span contenteditable="false">X</span></p>',
      '<ul><li>a<div>Z</div>b</li></ul>', '<ol><li>a</li><li>Z</li><ol><li>c</li></ol></ol>',
      '<ul><li><p>ab</p></li><li><p>Z</p></li></ul>', '<div>Z</div>'
    ])
  end

  it 'types into the empty last line a line break made, and breaks an empty host past its first line' do
    expect([
      typed('<p>abcd</p>', 'e.firstChild.firstChild', 4, %i[shift enter], 'Z').first,
      typed('<pre>ab</pre>', 'e.firstChild.firstChild', 2, :enter, 'Z').first,
      typed('ab<br><br>', 'e', 2, 'x').first,
      typed('<p>a b</p>', 'e.firstChild.firstChild', 2, %i[shift enter]).first,
      typed('<br>', 'e', 0, :enter, 'Z').first
    ]).to eq(['<p>abcd<br>Z</p>', '<pre>ab<br>Z</pre>', 'ab<br>x', '<p>a <br>b</p>', '<div><br></div><div>Z</div>'])
  end

  # A document in design mode is edited as a whole: its document element is an editing host (HTML §6.8.1), so its
  # elements are editable and `:read-write`, and keys sent to it — focused as design mode turned on — type at the
  # selection (Chrome, measured with its body, which Chrome leaves active).
  it 'edits a document in design mode' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><body><p>ab</p><script>document.designMode = "on"</script>']] })
    s.visit '/'
    s.execute_script("getSelection().collapse(document.querySelector('p').firstChild, 1)")
    s.find(:css, 'html').send_keys('z')
    on = s.evaluate_script("[document.querySelector('p').textContent, document.body.isContentEditable, document.querySelector('p').matches(':read-write')]")
    s.execute_script("document.designMode = 'off'")
    off = s.evaluate_script("[document.designMode, document.body.isContentEditable, document.querySelector('p').matches(':read-write')]")

    expect([on, off]).to eq([['azb', true, true], ['off', false, false]])
  end

  # …but a text control in it edits its own value, as one in any editing host does: its child text is its default.
  it 'types into a text control in an editing host as into its value' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><body><input id=i value=v><textarea id=t>tt</textarea><div contenteditable><input id=j></div><script>document.designMode = "on"</script>']] })
    s.visit '/'
    s.find(:css, '#i').send_keys('Z', :backspace, :backspace, 'Q')
    s.find(:css, '#t').send_keys('Q')
    s.find(:css, '#j').send_keys('R')

    expect(s.evaluate_script('[i.value, i.childNodes.length, t.value, t.defaultValue, j.value, j.childNodes.length]')).to eq(['Q', 0, 'ttQ', 'tt', 'R', 0])
  end

  # …and never one the keys were not sent to: an element its keydown makes an editing host types nothing into another
  # host the selection sits in (Chrome: no beforeinput, no input).
  it 'edits no host outside the element the keys were sent to' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><body><div id=ce contenteditable>foo</div><div id=dv tabindex=0>div</div>']] })
    s.visit '/'
    s.execute_script(<<~JS)
      dv.addEventListener('keydown', () => { dv.contentEditable = 'true'; });
      getSelection().collapse(ce.firstChild, 2);
      globalThis.inputs = 0;
      document.addEventListener('beforeinput', () => inputs++);
    JS
    s.find(:css, '#dv').send_keys('z')

    expect(s.evaluate_script('[ce.textContent, dv.textContent, inputs]')).to eq(['foo', 'div', 0])
  end

  # …in a host of its own: a list, or one inside a non-editable island inside another.
  it 'edits the host the selection is in' do
    hosts = lambda {|body, setup|
      s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body>#{body}"]] })
      s.visit '/'
      s.execute_script(setup)
      [:enter, 'Z'].each {|key| s.find(:css, '#e').send_keys(key) }
      s.evaluate_script('document.body.innerHTML')
    }
    expect([
      hosts.call('<ul id=e contenteditable><li>a</li><li><br></li></ul>', 'e.focus(); getSelection().collapse(e.children[1], 0)'),
      hosts.call(
        '<div id=e contenteditable><p>x<span contenteditable=false>Y<span contenteditable=true id=i>abcd</span></span>w</p></div>',
        "e.focus(); getSelection().collapse(document.getElementById('i').firstChild, 2)"
      )
    ]).to eq([
      '<ul id="e" contenteditable=""><li>a</li><li><br></li><li>Z</li></ul>',
      '<div id="e" contenteditable=""><p>x<span contenteditable="false">Y<span contenteditable="true" id="i">ab<br>Zcd</span></span>w</p></div>'
    ])
  end

  it 'splits an inline element of any name, drops one the split leaves empty, and keeps a selection to its host' do
    expect([
      typed('<p><ins>abcd</ins>ef</p>', "e.querySelector('ins').firstChild", 2, :enter, :enter, 'Z').first,
      typed('<p><x-y>abcd</x-y>ef</p>', "e.querySelector('x-y').firstChild", 2, :enter, :enter, 'Z').first,
      typed('<p><b>abcd</b>ef</p>', "e.querySelector('b').firstChild", 4, :enter, 'Z').first,
      typed('<ul><li><b>ab</b></li></ul>', "e.querySelector('b').firstChild", 2, :enter, 'Z').first,
      typed('a<span contenteditable="false">XY</span>b', 'e.firstChild', 0, %i[shift right], %i[shift right], 'x').first
    ]).to eq([
      '<p><ins>ab</ins></p><p><ins><br></ins></p><p><ins>Zcd</ins>ef</p>', '<p><x-y>ab</x-y></p><p><x-y><br></x-y></p><p><x-y>Zcd</x-y>ef</p>',
      # (…two Shift + Right select `a` and the non-editable island whole, which the typing replaces: Chrome and Firefox)
      '<p><b>abcd</b></p><p>Zef</p>', '<ul><li><b>ab</b></li><li><b>Z</b></li></ul>', 'xb'
    ])
    across = simulated_session(lambda {|_env|
      [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><div id=e contenteditable><p>ab</p></div><div id=f contenteditable>cd</div>']]
    }).tap {|s| s.visit '/' }
    across.execute_script(<<~JS)
      const e = document.getElementById('e'), g = getSelection();
      e.focus();
      g.collapse(e.querySelector('p').firstChild, 1);
      g.extend(document.getElementById('f').firstChild, 1);
    JS
    [:backspace, 'Z'].each {|key| across.find(:css, '#e').send_keys(key) }
    expect(across.evaluate_script('document.body.innerHTML')).to eq('<div id="e" contenteditable=""><p>aZ</p></div><div id="f" contenteditable="">cd</div>')
  end

  it 'inserts text of lines, a paragraph broken between each — CR LF one break, CR one too' do
    inserted = lambda {|html, at, from, to, text|
      session.evaluate_script(<<~JS)
        (() => {
          const e = document.getElementById('e'), g = getSelection();
          e.innerHTML = #{html.to_json};
          e.focus();
          g.setBaseAndExtent(#{at}, #{from}, #{at}, #{to});
          document.execCommand('insertText', false, #{text.to_json});
          const n = g.focusNode;
          return [e.innerHTML, (n.nodeType === 3 ? n.data : n.nodeName) + '@' + g.focusOffset];
        })()
      JS
    }
    expect([
      inserted.call('<p>x</p>', 'e.firstChild.firstChild', 1, 1, "a\nb\r\nc"),
      inserted.call('<p>x</p>', 'e.firstChild.firstChild', 1, 1, "\n\nq\n"),
      inserted.call('<p>x</p>', 'e.firstChild.firstChild', 1, 1, "a\rb"),
      inserted.call('<p>xyz</p>', 'e.firstChild.firstChild', 1, 2, "1\n2"),
      inserted.call('plain', 'e.firstChild', 5, 5, "L1\nL2")
    ]).to eq([
      ['<p>xa</p><p>b</p><p>c</p>', 'c@1'], ['<p>x</p><p><br></p><p>q</p><p><br></p>', 'P@0'], ['<p>xa</p><p>b</p>', 'b@1'],
      ['<p>x1</p><p>2z</p>', '2z@1'], ['<div>plainL1</div><div>L2</div>', 'L2@2']
    ])
  end

  it 'edits nothing where the selection is in no document — a shadow host taken out, a range a page moved out' do
    got = session.evaluate_script(<<~JS)
      (() => {
        const e = document.getElementById('e'), g = getSelection();
        const host = document.createElement('div');
        document.body.append(host);
        host.attachShadow({mode: 'open'}).innerHTML = '<div contenteditable>sh</div>';
        const inner = host.shadowRoot.firstChild;
        inner.focus();
        g.collapse(inner.firstChild, 1);
        host.remove();
        document.execCommand('insertText', false, 'Z');
        e.textContent = 'live';
        e.focus();
        g.collapse(e.firstChild, 4);
        const out = document.createElement('div');
        out.textContent = 'det';
        g.getRangeAt(0).setStart(out.firstChild, 1);
        document.execCommand('insertText', false, 'Q');
        return [inner.innerHTML, out.innerHTML, e.innerHTML];
      })()
    JS
    expect(got).to eq(%w[sh det live])
  end

  it "edits by the selection's anchor: none from outside its host or from an island, the focus kept out of one" do
    island = 'a<span contenteditable="false">XY</span>b'
    selected = lambda {|anchor, focus, key|
      session.execute_script(<<~JS)
        const e = document.getElementById('e'), g = getSelection();
        e.innerHTML = #{island.to_json};
        e.focus();
        g.collapse(#{anchor});
        g.extend(#{focus});
      JS
      session.find(:css, '#e').send_keys(key)
      session.evaluate_script("document.getElementById('e').innerHTML")
    }
    expect([
      selected.call('e.childNodes[1].firstChild, 1', 'e.lastChild, 1', 'x'),
      selected.call('e.childNodes[1].firstChild, 2', 'e.firstChild, 0', 'x'),
      selected.call('e.firstChild, 1', 'e.childNodes[1].firstChild, 1', 'x'),
      selected.call('document.body, 0', 'e.firstChild, 1', 'x')
    ]).to eq([island, island, 'ax<span contenteditable="false">XY</span>b', island])
  end

  # A user's typing at a caret after an element goes into its end where that holds a caret, through what shows nothing after
  # it — not into a void element, a raw-text one, a table's cell, an empty element or an island (Chrome, Firefox).
  it 'types into the end of what is before the caret only where it holds one' do
    session = simulated_session(lambda {|_env|
      [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><div id=e contenteditable></div>']]
    }).tap {|s| s.visit '/' }
    typed = lambda {|html|
      session.execute_script(<<~JS)
        const e = document.getElementById('e');
        e.innerHTML = #{html.to_json};
        e.focus();
        const p = e.firstElementChild;
        getSelection().collapse(p, p.childNodes.length);
      JS
      session.find(:css, '#e').send_keys('T')
      session.evaluate_script("document.getElementById('e').innerHTML")
    }
    expect(typed.call('<p><b>x</b></p>')).to eq('<p><b>xT</b></p>')
    expect(typed.call('<p><b>a<br></b></p>')).to eq('<p><b>aT<br></b></p>')
    expect(typed.call('<p>a<style>x{}</style></p>')).to eq('<p>aT<style>x{}</style></p>')
    expect(typed.call('<p>a<script>1</script></p>')).to eq('<p>aT<script>1</script></p>')
    expect(typed.call('<p>a<b></b></p>')).to eq('<p>aT<b></b></p>')
    expect(typed.call('<p>a<span style="display:none">h</span></p>')).to eq('<p>aT<span style="display:none">h</span></p>')
    expect(typed.call('<p>a<select><option>o</option></select></p>')).to eq('<p>a<select><option>o</option></select>T</p>')
    expect(typed.call('<div><table><tbody><tr><td>c</td></tr></tbody></table></div>')).to eq('<div><table><tbody><tr><td>c</td></tr></tbody></table>T</div>')
    expect(typed.call('<p><b>a<span contenteditable="false">r</span></b></p>')).to eq('<p><b>a<span contenteditable="false">r</span></b>T</p>')
  end

  # …and the line feed that ends a text stays as the text before it is replaced, whatever else is selected of it (Chrome 159 and
  # Firefox 162; of a feed selected too the two part: Chrome keeps it, Firefox, and the driver, doesn't)
  it 'keeps the line feed that ends the text typed over' do
    replaced = lambda {|html, from, to|
      session.evaluate_script(<<~JS)
        (() => {
          const e = document.getElementById('e');
          e.style.whiteSpace = 'pre-wrap';
          e.innerHTML = #{html.to_json};
          e.focus();
          const t = e.firstChild.firstChild;
          getSelection().setBaseAndExtent(t, #{from}, t, #{to});
          document.execCommand('insertText', false, 'q');
          return e.innerHTML;
        })()
      JS
    }
    expect([
      replaced.call("<p>abc\n</p>", 0, 3),
      replaced.call("<p>x\nabc\n</p>", 2, 5),
      replaced.call("<div>abc\n<p>p</p></div>", 0, 3)
    ]).to eq(["<p>q\n</p>", "<p>x\nq\n</p>", "<div>q\n<p>p</p></div>"])
  end
end
