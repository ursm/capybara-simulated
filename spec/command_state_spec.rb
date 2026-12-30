# frozen_string_literal: true

require 'capybara/simulated'
require 'rack'
require_relative 'support/session_teardown'

# `queryCommandIndeterm` / `queryCommandState` / `queryCommandValue` as the execCommand draft defines them for the
# commands the engine carries out (command_state.rs): read off what the selection's range effectively contains, by the
# styles as they are — a `<b>`, a class and a `<font>` alike. Chrome (measured 2026-12-09) answers the same indeterminate
# flags and states, bar two the draft says otherwise: it gives a state command the VALUE "true" / "false" (the draft:
# no value, the empty string), and it calls a selection over an `ol` and a `ul`, or a list and a paragraph, not
# indeterminate (the draft's "mixed" list states are).
RSpec.describe 'queryCommandState, queryCommandIndeterm and queryCommandValue' do
  html = <<~HTML
    <!DOCTYPE html><meta charset="utf-8"><style>.u{text-decoration:underline}</style>
    <div id="e" contenteditable><p id="p1">plain <b id="b">bold</b> <i>it</i> <span class="u">und</span> <sub>s</sub><font size="5" color="red">big</font></p><p id="p2" style="text-align:center">centre</p><ul><li id="li">item</li></ul><ol><li id="oli">o</li></ol></div>
    <p id="fixed">not editable</p>
    <script>
      const t = (id) => document.getElementById(id);
      const sel = (a, ao, b, bo) => getSelection().setBaseAndExtent(a, ao, b, bo);
      const inside = (el) => sel(el.firstChild, 0, el.firstChild, el.firstChild.length);
      const q = (c) => [document.queryCommandIndeterm(c), document.queryCommandState(c), document.queryCommandValue(c)];
    </script>
  HTML
  let(:session) { simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }) }

  def query(select, *commands)
    session.visit('/')
    session.evaluate_script("(() => { #{select}; return #{commands.to_json}.map(q); })()")
  end

  it 'answers false and the empty string with no selection, and for a command with no state' do
    expect(query('getSelection().removeAllRanges()', 'bold', 'foreColor', 'justifyLeft')).to eq([[false, false, '']] * 3)
    expect(query("inside(t('b'))", 'insertText', 'nosuch')).to eq([[false, false, '']] * 2)
  end

  it 'reads an inline state off the formattable nodes the range effectively contains' do
    expect(query("inside(t('b'))", 'bold', 'italic')).to eq([[false, true, ''], [false, false, '']])
    expect(query("sel(t('p1').firstChild, 0, t('p1').firstChild, 3)", 'bold')).to eq([[false, false, '']])
    expect(query("sel(t('p1').firstChild, 0, t('b').firstChild, 2)", 'bold')).to eq([[true, false, '']])
    expect(query("inside(t('p1').querySelector('i'))", 'ITALIC')).to eq([[false, true, '']])
  end

  it 'reads a collapsed selection off its node' do
    expect(query("sel(t('b').firstChild, 1, t('b').firstChild, 1)", 'bold')).to eq([[false, true, '']])
  end

  it 'reads a decoration off a style sheet rule, and a script off its element' do
    expect(query("inside(t('p1').querySelector('.u'))", 'underline', 'strikethrough')).to eq([[false, true, ''], [false, false, '']])
    expect(query("inside(t('p1').querySelector('sub'))", 'subscript', 'superscript')).to eq([[false, true, ''], [false, false, '']])
  end

  it "answers a value command's resolved value" do
    expect(query("inside(t('p1').querySelector('font'))", 'foreColor', 'backColor')).to eq(
      [[false, false, 'rgb(255, 0, 0)'], [false, false, 'rgba(0, 0, 0, 0)']]
    )
    expect(query("sel(t('b').firstChild, 0, t('p1').querySelector('font').firstChild, 1)", 'foreColor').dig(0, 0)).to be(true)
  end

  it 'reads an alignment off the blocks of the block-extended range' do
    expect(query("inside(t('b'))", 'justifyLeft', 'justifyCenter')).to eq([[false, true, 'left'], [false, false, 'left']])
    expect(query("inside(t('p2'))", 'justifyLeft', 'justifyCenter')).to eq([[false, false, 'center'], [false, true, 'center']])
    expect(query("sel(t('p1').firstChild, 0, t('p2').firstChild, 3)", 'justifyLeft', 'justifyCenter')).to eq(
      [[true, false, 'left'], [true, false, 'left']]
    )
  end

  it "reads a list command off the selection's list state" do
    expect(query("inside(t('li'))", 'insertUnorderedList', 'insertOrderedList')).to eq([[false, true, ''], [false, false, '']])
    expect(query("sel(t('li').firstChild, 0, t('oli').firstChild, 1)", 'insertUnorderedList', 'insertOrderedList')).to eq(
      [[true, false, ''], [true, false, '']]
    )
    expect(query("sel(t('p2').firstChild, 0, t('li').firstChild, 1)", 'insertUnorderedList', 'insertOrderedList')).to eq(
      [[true, false, ''], [false, false, '']]
    )
  end

  it "answers a font size as a legacy one, which fontSize sets" do
    expect(query("inside(t('p1').querySelector('font'))", 'fontSize')).to eq([[false, false, '5']])
    expect(query("inside(t('b'))", 'fontSize')).to eq([[false, false, '3']])
    session.execute_script(<<~JS)
      window.inputs = [];
      t('e').addEventListener('input', (e) => inputs.push(e.data));
      inside(t('b'));
      document.execCommand('fontSize', false, '+3');
    JS
    expect(session.evaluate_script("[t('b').innerHTML, q('fontSize')[2], inputs, getSelection().anchorNode.parentNode.localName]")).to eq(
      ['<font size="6">bold</font>', '6', [nil], 'font']
    )
    # (…the integer its value starts with, whatever follows it, "1." and "1e1" 1 — Chrome, Firefox; the draft has "1." and
    # "2em" no valid floating-point number: "big" and ".5" start with none)
    expect(session.evaluate_script("['big', '.5', '', '+'].map((v) => document.execCommand('fontSize', false, v))")).to eq([false] * 4)
    expect(session.evaluate_script("['1.', '1e1'].map((v) => [document.execCommand('fontSize', false, v), t('b').innerHTML])")).to eq([[true, '<font size="1">bold</font>']] * 2)
  end

  # (…where the draft leaves text its element, or the page, has made that size: Chrome 159, Firefox 162)
  it 'says a size the text has by no `<font>` in one, once' do
    session.visit('/')
    session.execute_script("document.body.style.fontSize = '100%'; inside(t('b'))")
    expect(session.evaluate_script("['3', '+0', '-0'].map((v) => [document.execCommand('fontSize', false, v), t('b').innerHTML])")).to eq(
      [[true, '<font size="3">bold</font>']] * 3
    )
  end

  # …but leaves text nothing gives a size, which is of size 3, as Chrome 159 does (measured 2026-12-30: Firefox 162 puts a
  # `<font>` on it), whatever a `medium` says it is.
  it 'leaves text of the default size as it is' do
    session.visit('/')
    session.execute_script("inside(t('b'))")
    expect(session.evaluate_script("['3', '6', '3'].map((v) => [document.execCommand('fontSize', false, v), t('b').innerHTML])")).to eq(
      [[true, 'bold'], [true, '<font size="6">bold</font>'], [true, 'bold']]
    )
    session.execute_script("document.body.style.fontSize = 'medium'")
    expect(session.evaluate_script("[document.execCommand('fontSize', false, '3'), t('b').innerHTML]")).to eq([true, 'bold'])
  end

  # Chrome and Firefox keep `[foo]` selected through a list command (the draft's "restore the values").
  it 'keeps the selection through a list command' do
    session.visit('/')
    session.execute_script("inside(t('b')); document.execCommand('insertOrderedList')")
    expect(session.evaluate_script("[getSelection().toString(), t('b').closest('li') !== null, q('insertOrderedList'), q('insertUnorderedList')]")).to eq(
      ['bold', true, [false, true, ''], [false, false, '']]
    )
    session.execute_script("document.execCommand('insertUnorderedList')")
    expect(session.evaluate_script("[getSelection().toString(), t('b').closest('ul') !== null]")).to eq(['bold', true])
    session.execute_script("document.execCommand('insertUnorderedList')")
    expect(session.evaluate_script("[getSelection().toString(), t('b').closest('ul')]")).to eq(['bold', nil])
  end

  it 'answers nothing while a text control is focused' do
    session.visit('/')
    session.execute_script("inside(t('b')); const i = document.createElement('input'); document.body.append(i); i.focus()")
    expect(session.evaluate_script("q('bold')")).to eq([false, false, ''])
  end

  it 'counts no node that is not editable' do
    expect(query("inside(t('fixed'))", 'justifyLeft')).to eq([[false, false, 'left']])
  end

  it 'follows the command that changes it' do
    session.visit('/')
    states = session.evaluate_script(<<~JS)
      (() => {
        sel(t('p1').firstChild, 0, t('p1').firstChild, 5);
        const before = document.queryCommandState('bold');
        document.execCommand('bold');
        return [before, document.queryCommandState('bold')];
      })()
    JS
    expect(states).to eq([false, true])
  end
end
