# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# Backspace and Delete in an editing host are the engine's (editing_delete.rs): a character or (Control) a word back or
# forward, or the selection; a range across blocks joins them; the inline elements a deletion empties go; the white
# space it brings together stays as the line showed it. Every expectation is Chrome's.
RSpec.describe 'deleting in an editing host' do
  let(:session) {
    simulated_session(lambda {|_env|
      [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><div id=e contenteditable style="width:300px;font:16px monospace"></div>']]
    }).tap {|s| s.visit '/' }
  }

  # The nodes a case names its places by.
  def pick
    <<~JS
      ({
        t0: () => e.firstChild, b0: () => e.querySelector('b').firstChild, p1t: () => e.children[1].firstChild,
        p0t: () => e.children[0].firstChild, p1: () => e.children[1], last: () => e.lastChild,
        li1t: () => e.querySelectorAll('li')[1].firstChild, p2t: () => e.children[2].firstChild
      })
    JS
  end

  def delete(html, at, offset, key, to = nil)
    session.execute_script(<<~JS)
      const e = document.getElementById('e'), p = #{pick};
      e.innerHTML = #{html.to_json};
      e.focus();
      getSelection().collapse(p[#{at.to_json}](), #{offset});
      #{to ? "getSelection().extend(p[#{to[0].to_json}](), #{to[1]});" : ''}
    JS
    session.find(:css, '#e').send_keys(key)
    session.evaluate_script(<<~JS)
      (() => {
        const g = getSelection(), n = g.focusNode;
        return [document.getElementById('e').innerHTML, (n.nodeType === 3 ? n.data : n.nodeName) + '@' + g.focusOffset];
      })()
    JS
  end

  # A deletion that has nothing to take tells its `beforeinput` the caret's own range (Chrome 159, Firefox 162).
  it 'names the caret as what a deletion with nothing to delete would remove' do
    session.execute_script(<<~JS)
      e.innerHTML = '<p>ab</p>';
      window.seen = [];
      e.addEventListener('beforeinput', (ev) => seen.push([ev.inputType, ev.getTargetRanges().map((r) => [r.startContainer.data, r.startOffset, r.endOffset])]));
      e.focus();
      getSelection().collapse(e.firstChild.firstChild, 0);
    JS
    editor = session.find(:css, '#e')
    editor.send_keys(:backspace)
    session.execute_script('getSelection().collapse(e.firstChild.firstChild, 2)')
    editor.send_keys(:delete)
    expect(session.evaluate_script('seen')).to eq([['deleteContentBackward', [['ab', 0, 0]]], ['deleteContentForward', [['ab', 2, 2]]]])
  end

  it 'deletes a character, back or forward, past an inline edge, an image, a line break and a surrogate pair' do
    expect([
      delete('abcdef', 't0', 3, :backspace),
      delete('abcdef', 't0', 3, :delete),
      delete('ab<b>cd</b>', 'b0', 0, :backspace),
      delete('ab<i>cd</i>', 't0', 2, :delete),
      delete('ab<br>cd', 'last', 0, :backspace),
      delete('ab<img src="data:,">cd', 'last', 0, :backspace),
      delete("a\u{1F600}b", 't0', 3, :backspace),
      delete('abc', 't0', 3, :delete),
      delete('abc', 't0', 0, :backspace)
    ]).to eq([
      %w[abdef abdef@2], %w[abcef abcef@3], ['a<b>cd</b>', 'a@1'], ['ab<i>d</i>', 'ab@2'], %w[abcd ab@2],
      %w[abcd ab@2], %w[ab ab@1], %w[abc abc@3], %w[abc abc@0]
    ])
  end

  it 'joins blocks, drops an empty line, removes an inline element it empties' do
    expect([
      delete('<p>aaa</p><p>bbb</p>', 'p1t', 0, :backspace),
      delete('<p>aaa</p><p>bbb</p>', 'p0t', 3, :delete),
      delete('<p>aaa</p><p><br></p>', 'p1', 0, :backspace),
      delete('<ul><li>aa</li><li>bb</li></ul>', 'li1t', 0, :backspace),
      delete('<p>aaa</p><p>bbb</p>', 'p0t', 1, :backspace, ['p1t', 2]),
      delete('abcdef', 't0', 1, :delete, ['t0', 4]),
      delete('x<b>y</b>z', 'b0', 1, :backspace)
    ]).to eq([
      ['<p>aaabbb</p>', 'aaabbb@3'], ['<p>aaabbb</p>', 'aaabbb@3'], ['<p>aaa</p>', 'aaa@3'],
      ['<ul><li>aabb</li></ul>', 'aabb@2'], ['<p>ab</p>', 'ab@1'], %w[aef aef@1], %w[xz x@1]
    ])
  end

  it 'deletes a word, keeping the white space it brings together' do
    expect([
      delete('foo bar baz', 't0', 7, %i[control backspace]),
      delete('foo bar baz', 't0', 4, %i[control delete])
    ]).to eq([["foo&nbsp; baz", "foo  baz@4"], ["foo&nbsp; baz", "foo  baz@4"]])
  end

  # What it runs together shows as it shows: the spaces after a line's first part one no-break space, a space kept beside
  # the one before the deleted element a no-break one, down an inline element too (Chrome, Firefox).
  it 'collapses the white space a selection leaves' do
    html = lambda {|markup, from, to|
      session.execute_script(<<~JS)
        const e = document.getElementById('e');
        e.innerHTML = #{markup.to_json};
        e.focus();
        const at = (w) => w === 'b' ? e.querySelector('b').lastChild : e.firstChild.firstChild;
        getSelection().setBaseAndExtent(at(#{from[0].to_json}), #{from[1]}, at(#{to[0].to_json}), #{to[1]});
      JS
      session.find(:css, '#e').send_keys(:delete)
      session.evaluate_script("document.getElementById('e').innerHTML")
    }
    expect(html.call('<p>abc <b>def</b>  ghi</p>', ['t', 0], ['b', 3])).to eq('<p>&nbsp;ghi</p>')
    expect(html.call('<p>abc <b>def</b><i> ghi</i></p>', ['t', 0], ['b', 3])).to eq('<p><i>&nbsp;ghi</i></p>')
    expect(html.call('<p>abc <b>def</b> ghi</p>', ['b', 0], ['b', 3])).to eq('<p>abc &nbsp;ghi</p>')
  end

  # …none, and Backspace goes on from its start: `delete` twice, of a selection from the end of a text to that of its block
  # (Firefox; Chrome takes a character at the first too) — but one in a non-editable island, which stays as it is (both).
  it 'collapses a selection that holds nothing' do
    html = lambda {|markup, from, to|
      session.evaluate_script(<<~JS)
        (() => {
          const e = document.getElementById('e');
          e.innerHTML = #{markup.to_json};
          e.focus();
          getSelection().setBaseAndExtent(e.querySelector(#{from.to_json}).firstChild, 2, e.querySelector(#{to.to_json}), 1);
          return [1, 2].map(() => (document.execCommand('delete'), `${e.innerHTML} ${getSelection().isCollapsed}`));
        })()
      JS
    }
    expect(html.call('<p>ab</p>', 'p', 'p')).to eq(['<p>ab</p> true', '<p>a</p> true'])
    expect(html.call('<p>a<b>bc</b>d</p>', 'b', 'b')).to eq(['<p>a<b>bc</b>d</p> true', '<p>a<b>b</b>d</p> true'])
    expect(html.call('<ul><li>ab</li></ul>', 'li', 'li')).to eq(['<ul><li>ab</li></ul> true', '<ul><li>a</li></ul> true'])
    expect(html.call('<p contenteditable="false">ab</p>', 'p', 'p')).to all(end_with('</p> false'))
  end

  # …with no `input`, and nothing for `undo` to take back or for `redo` to lose (Firefox; Chrome's `forwardDelete` too).
  it 'records nothing of a deletion of nothing' do
    expect(session.evaluate_script(<<~JS)).to eq([[], false, 'ab', ['historyRedo'], 'abQ'])
      (() => {
        const e = document.getElementById('e');
        const heard = [];
        const deleteNothing = () => {
          getSelection().setBaseAndExtent(e.firstChild.firstChild, 2, e.firstChild, 1);
          document.execCommand('forwardDelete');
        };
        e.addEventListener('input', (ev) => heard.push(ev.inputType));
        e.innerHTML = '<p>ab</p>';
        e.focus();
        deleteNothing();
        const first = [[...heard], document.execCommand('undo')];
        getSelection().collapse(e.firstChild.firstChild, 2);
        document.execCommand('insertText', false, 'Q');
        document.execCommand('undo');
        const undone = e.textContent;
        heard.length = 0;
        deleteNothing();
        document.execCommand('redo');
        return [...first, undone, heard, e.textContent];
      })()
    JS
  end

  # …but markup put in its place is taken back to the selection it was put over (Firefox, and Chrome but for where that ends).
  it 'selects nothing again as markup put over it is undone' do
    expect(session.evaluate_script(<<~JS)).to eq(['<p>ab<i>Z</i></p><p>cd</p>', '<p>ab</p><p>cd</p>', 2, 1, false])
      (() => {
        const e = document.getElementById('e');
        e.innerHTML = '<p>ab</p><p>cd</p>';
        e.focus();
        getSelection().setBaseAndExtent(e.firstChild.firstChild, 2, e, 1);
        document.execCommand('insertHTML', false, '<i>Z</i>');
        const made = e.innerHTML;
        document.execCommand('undo');
        const { anchorOffset, focusOffset, isCollapsed } = getSelection();
        return [made, e.innerHTML, anchorOffset, focusOffset, isCollapsed];
      })()
    JS
  end

  # …and one that starts between children stays as it is: what is typed over it goes in the element it ends in (Chrome,
  # Firefox), or on the line whose `<br>` it starts after.
  it 'leaves a selection of nothing from between children' do
    typed = lambda {|markup, from, offset, to, end_offset|
      session.evaluate_script(<<~JS)
        (() => {
          const e = document.getElementById('e');
          e.innerHTML = #{markup.to_json};
          e.focus();
          getSelection().setBaseAndExtent(e.querySelector(#{from.to_json}), #{offset}, #{to}, #{end_offset});
          document.execCommand('delete');
          document.execCommand('insertText', false, 'Q');
          return e.innerHTML;
        })()
      JS
    }
    expect(typed.call('<p><b>ab</b></p>', 'p', 0, "e.querySelector('b').firstChild", 0)).to eq('<p><b>Qab</b></p>')
    expect(typed.call('<p>ab<br></p><p>cd</p>', 'p', 2, 'e', 1)).to eq('<p>abQ</p><p>cd</p>')
  end

  # …the innerHTML a deletion leaves, the caret at the node `at` (a script expression over `e`, the host) and `offset`.
  def deleted(html, at, offset, key, to = nil)
    session.execute_script(<<~JS)
      const e = document.getElementById('e');
      e.innerHTML = #{html.to_json};
      e.focus();
      getSelection().collapse(#{at}, #{offset});
      #{to ? "getSelection().extend(#{to[0]}, #{to[1]});" : ''}
    JS
    session.find(:css, '#e').send_keys(key)
    session.evaluate_script("document.getElementById('e').innerHTML")
  end

  it "joins no table's cells, and takes a non-editable island whole" do
    table = '<table><tbody><tr><td>aa</td><td>bb</td></tr></tbody></table>'
    expect([
      deleted(table, "e.querySelectorAll('td')[1].firstChild", 0, :backspace),
      deleted(table, "e.querySelector('td').firstChild", 2, :delete),
      deleted('<p>aa</p><table><tr><td>bb</td></tr></table>', "e.querySelector('td').firstChild", 0, :backspace),
      deleted('<p>aa</p><table><tr><td>bb</td></tr></table>', "e.querySelector('p').firstChild", 1, :backspace, ["e.querySelector('td').firstChild", 1]),
      deleted('a<span contenteditable="false">XX</span>b', 'e.lastChild', 0, :backspace),
      deleted('a<span contenteditable="false">XX</span>b', 'e.firstChild', 1, :delete),
      deleted('<p>a</p><div contenteditable="false">XX</div><p>b</p>', 'e.lastChild.firstChild', 0, :backspace)
    ]).to eq([
      table, table, '<p>aa</p><table><tbody><tr><td>bb</td></tr></tbody></table>',
      '<p>a</p><table><tbody><tr><td>b</td></tr></tbody></table>', 'ab', 'ab', '<p>ab</p>'
    ])
  end

  it 'joins a block it holds or that holds it, and leaves no emptied element behind' do
    expect([
      deleted('aa<p>bb</p>', "e.querySelector('p').firstChild", 0, :backspace),
      deleted('<p>aa</p>bb', 'e.lastChild', 0, :backspace),
      deleted('<ul><li>aa<ul><li>bb</li></ul></li></ul>', "e.querySelectorAll('li')[1].firstChild", 0, :backspace),
      deleted('ab<b>c</b>d', 'e.firstChild', 2, :delete),
      deleted('ab<b>cd</b>e', 'e.firstChild', 1, :backspace, ["e.querySelector('b').firstChild", 2]),
      deleted('a', 'e.firstChild', 1, :backspace)
    ]).to eq(['aabb', '<p>aabb</p>', '<ul><li>aabb</li></ul>', 'abd', 'ae', '<br>'])
  end

  it 'joins out of the inline elements around the start, keeps the next line, and its own' do
    expect([
      deleted('<div><b>aa</b><p>bb</p></div>', "e.querySelector('p').firstChild", 0, :backspace),
      deleted('<a href="#">aa</a><p>bb</p>', "e.querySelector('p').firstChild", 0, :backspace),
      deleted('<b>aa</b><p>bb</p>', "e.querySelector('b').firstChild", 2, :delete),
      deleted('aa<p>bb</p>cc', "e.querySelector('p').firstChild", 0, :backspace),
      deleted('<p>a</p>bb<br>cc', 'e.childNodes[1]', 0, :backspace),
      deleted('<p>aa</p><p>bb</p>', 'e', 1, :delete, ['e.lastChild.firstChild', 1])
    ]).to eq([
      '<div><b>aa</b>bb</div>', '<a href="#">aa</a>bb', '<b>aa</b>bb', 'aabb<br>cc', '<p>abb</p>cc', '<p>aa</p><p>b</p>'
    ])
  end

  it 'takes a rule whole, joins beside an image and across a block island at the joint, and deletes a selection only up to the island it ends in' do
    island = 'a<span contenteditable="false">XY</span>bc'
    nested = 'a<span contenteditable="false">X<span contenteditable="true">yz</span>X</span>b'
    expect([
      delete('<p>a</p><hr><p>b</p>', 'p2t', 0, :backspace),
      delete('<p>a</p><hr><p>b</p>', 'p0t', 1, :delete),
      delete('<p>a</p><img style="display:block" src="data:,"><p>b</p>', 'p2t', 0, :backspace).first,
      delete('<p>a</p><div contenteditable="false">XX</div><p>b</p>', 'p2t', 0, :backspace),
      deleted(island, 'e.firstChild', 0, :backspace, ['e.childNodes[1].firstChild', 1]),
      deleted(nested, 'e.lastChild', 0, :backspace)
    ]).to eq([
      ['<p>a</p><p>b</p>', 'b@0'], ['<p>a</p><p>b</p>', 'a@1'], '<p>a</p><img style="display:block" src="data:,">b', ['<p>ab</p>', 'ab@1'], island.delete_prefix('a'), nested
    ])
  end

  # …and where the caret goes — what a "Z" typed after the deletion shows.
  def typed(html, at, offset, key, to = nil)
    deleted(html, at, offset, key, to)
    session.find(:css, '#e').send_keys('Z')
    session.evaluate_script("document.getElementById('e').innerHTML")
  end

  it 'keeps a block island nothing joins across, and puts the caret where the deletion leaves the line' do
    island = '<div contenteditable="false">XX</div>'
    expect([
      typed("#{island}<p>b</p>", 'e.lastChild.firstChild', 0, :backspace),
      typed("<p>a</p>#{island}", 'e.firstChild.firstChild', 1, :delete),
      typed('<span contenteditable="false">X</span><p>bb</p>', 'e.lastChild.firstChild', 0, :backspace),
      typed('aa<span contenteditable="false">X</span><p>bb</p>', 'e.lastChild.firstChild', 0, :backspace),
      typed('<p>aa</p><p>bb</p>', 'e', 1, :delete, ['e.lastChild.firstChild', 1]),
      typed("<p>a</p>#{island}<p>b</p>", 'e.firstChild.firstChild', 1, :delete),
      deleted("aa<p>bb</p>\n", "e.querySelector('p').firstChild", 0, :backspace),
      deleted('aa<p>bb</p><br>cc', "e.querySelector('p').firstChild", 0, :backspace),
      typed("a#{island}<p>b</p>", 'e.lastChild.firstChild', 0, :backspace),
      typed("<p>a</p>\n#{island}\n<p>b</p>", 'e.lastChild.firstChild', 0, :backspace)
    ]).to eq([
      "#{island}<p>Zb</p>", "<p>aZ</p>#{island}", '<p>Zbb</p>', 'aaZbb', '<p>aa</p><p>Zb</p>', '<p>aZb</p>', "aabb\n",
      'aabb<br><br>cc', 'aZb', '<p>aZb</p>'
    ])
  end

  it "leaves an emptied line's `<br>` for the text typed into it to replace" do
    expect([
      typed('a', 'e.firstChild', 1, :backspace),
      typed('<ul><li>a</li></ul>', "e.querySelector('li').firstChild", 1, :backspace),
      typed('<p>aa</p><p>bb</p>', 'e.firstChild.firstChild', 0, :backspace, ['e.lastChild.firstChild', 2]),
      typed('ab<br>', 'e.firstChild', 2, :backspace)
    ]).to eq(['Z', '<ul><li>Z</li></ul>', '<p>Z</p>', 'aZ<br>'])
  end
end
