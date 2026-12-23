# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/chrome_figures'

# `field-sizing: content` (CSS Forms 1 §7.1, HTML §15.5): a control as large as what it shows, whatever its `rows`, `cols`
# and `size` say. Every figure is Chrome's of the same markup, to a pixel; Firefox's differ by the widths of its own text
# and 2px of padding, and an empty control of both keeps the room of its caret.
RSpec.describe '`field-sizing: content`' do
  content = 'field-sizing:content;font:inherit'

  # (…its last line one of its own after a trailing newline, and its white space preserved under any `white-space`, as both
  # engines have it)
  it 'sizes a textarea by its value, or its placeholder' do
    expect_boxes(
      %(<textarea class="m" style="#{content}"></textarea>) =>
        [[0, 0, 7, 28]],
      %(<textarea class="m" style="#{content}" rows="5" cols="40">foo&#10;ba</textarea>) =>
        [[0, 0, 35, 50]],
      %(<textarea class="m" style="#{content}">foo&#10;</textarea>) =>
        [[0, 0, 35, 50]],
      %(<textarea class="m" style="#{content}" placeholder="holder text"></textarea>) =>
        [[0, 0, 112, 28]],
      %(<textarea class="m" style="#{content}" placeholder="holder text">v</textarea>) =>
        [[0, 0, 16, 28]],
      %(<textarea class="m" style="#{content}">The quick brown fox jumps over the lazy dog</textarea>) =>
        [[0, 0, 300, 50]],
      %(<textarea class="m" style="#{content}" wrap="off">The quick brown fox jumps over the lazy dog</textarea>) =>
        [[0, 0, 419, 28]],
      %(<textarea class="m" style="#{content};white-space:nowrap">a  b&#10;c</textarea>) =>
        [[0, 0, 44, 50]],
      %(<textarea class="m" style="#{content};width:100px;max-height:50px">The quick brown fox</textarea>) =>
        [[0, 0, 106, 50]],
      %(<textarea class="m" style="#{content};width:100%;box-sizing:border-box;min-height:80px">The</textarea>) =>
        [[0, 0, 300, 80]],
      %(<i class="m">x</i><textarea class="m" style="#{content}">foo&#10;bar</textarea>) =>
        [[0, 33, 10, 22], [10, 0, 35, 50]],
      %(<textarea class="m" style="#{content};text-indent:50px"></textarea>) =>
        [[0, 0, 56, 28]],
      %(<textarea class="m" style="#{content};text-indent:50px hanging"></textarea>) =>
        [[0, 0, 7, 28]]
    )
  end

  it 'contributes the content to its container' do
    expect_boxes(
      %(<div style="display:flex"><textarea class="m" style="#{content}">The quick</textarea><b class="m">x</b></div>) =>
        [[0, 0, 92, 28], [92, 0, 10, 28]],
      %(<div style="display:flex"><textarea class="m" style="#{content};flex:1;min-width:0">The quick brown fox jumps over the lazy dog</textarea><b class="m">x</b></div>) =>
        [[0, 0, 290, 50], [290, 0, 10, 50]],
      %(<div style="display:flex;flex-direction:column;align-items:start"><textarea class="m" style="#{content}">The quick</textarea><input class="m" style="#{content}" value="foo"></div>) =>
        [[0, 0, 92, 28], [0, 28, 37, 28]],
      %(<div style="display:grid;grid-template-columns:min-content max-content"><textarea class="m" style="#{content}">The quick brown fox</textarea><b class="m">x</b></div>) =>
        [[0, 0, 54, 94], [54, 0, 10, 94]],
      %(<div class="m" style="width:min-content"><textarea class="m" style="#{content}">The quick brown fox</textarea></div>) =>
        [[0, 0, 54, 99], [0, 0, 54, 94]],
      %(<div class="m" style="width:min-content"><input class="m" style="#{content};max-width:100%" value="The quick"></div>) =>
        [[0, 0, 94, 28], [0, 0, 94, 28]],
      %(<div style="display:flex"><input class="m" style="#{content}" value="The quick brown fox jumps over the lazy dog"><b class="m">x</b></div>) =>
        [[0, 0, 421, 28], [421, 0, 10, 28]]
    )
  end

  # (…a number field's as wide as the value, beside its spinner; a button and a checkbox are as they were)
  it 'sizes a text field by its value, or its placeholder' do
    expect_boxes(
      %(<input class="m" style="#{content}" size="40">) =>
        [[0, 0, 9, 28]],
      %(<input class="m" style="#{content}" value="foo  bar">) =>
        [[0, 0, 85, 28]],
      %(<input class="m" style="#{content}" placeholder="holder">) =>
        [[0, 0, 66, 28]],
      %(<input class="m" style="#{content}" placeholder="holder" value="v">) =>
        [[0, 0, 18, 28]],
      %(<input type="password" class="m" style="#{content}" value="abc">) =>
        [[0, 0, 37, 28]],
      %(<input type="number" class="m" style="#{content}" value="1234" max="9">) =>
        [[0, 0, 61, 28]],
      %(<input class="m" style="#{content};min-width:100px" value="a"><input class="m" style="#{content};max-width:50px" value="abcdefghi">) =>
        [[0, 0, 108, 28], [108, 0, 58, 28]],
      %(<input type="checkbox" class="m" style="#{content}"><input type="submit" class="m" style="#{content}" value="Go">) =>
        [[4, 7, 13, 13], [20, 0, 35, 28]]
    )
  end

  # (…a drop-down by the option it shows, a list box by all of them)
  it 'sizes a select by its options' do
    expect_boxes(
      %(<select class="m" style="#{content}"><option>a</option><option selected>abc</option><option>abcdefghi</option></select>) =>
        [[0, 0, 51, 26]],
      %(<select class="m" style="#{content}" size="2"><option class="m">a</option><option class="m">abc</option><option class="m">abcd</option></select>) =>
        [[0, 0, 44, 71], [1, 1, 42, 23], [1, 24, 42, 23], [1, 47, 42, 23]],
      %(<select class="m" style="#{content}" multiple></select>) =>
        [[0, 20, 2, 2]],
      %(<select class="m" style="#{content};height:40px" multiple><option class="m">a</option><option class="m">abc</option><option class="m">abcd</option></select>) =>
        [[0, 0, 44, 40], [1, 1, 42, 23], [1, 24, 42, 23], [1, 47, 42, 23]],
      # (…no text beside them, and in one piece and one column: Chrome, where Firefox takes `columns`)
      %(<select class="m" style="#{content}" multiple>text<option class="m">abc</option></select>) =>
        [[0, 0, 35, 25], [1, 1, 33, 23]],
      %(<select class="m" style="#{content};columns:2" multiple><option class="m">a</option><option class="m">b</option></select>) =>
        [[0, 0, 16, 48], [1, 1, 14, 23], [1, 24, 14, 23]],
      %(<div style="columns:2"><select class="m" style="#{content};display:block;overflow:visible" multiple><option class="m">a</option><option class="m">b</option></select></div>) =>
        [[0, 0, 16, 48], [1, 1, 14, 23], [1, 24, 14, 23]]
    )
  end

  describe 'as its content changes' do
    let(:session) {
      html = <<~HTML
        <!doctype html><meta charset="utf-8">
        <style>body { margin: 0; font: 16px/22px monospace } textarea, input, select { field-sizing: content; font: inherit; border: 0; padding: 0; appearance: none }</style>
        <div style="display:flex;width:300px"><textarea id="t"></textarea><b id="after">x</b></div>
        <input id="i"><br>
        <select id="s"><option>a</option><option>abcd</option></select>
        <div id="below">x</div>
      HTML
      simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] }).tap {|s| s.visit '/' }
    }

    def size(id)
      session.evaluate_script("(r => [r.width, r.height].map(Math.round))(document.getElementById('#{id}').getBoundingClientRect())")
    end

    def offset(id, side)
      session.evaluate_script("Math.round(document.getElementById('#{id}').getBoundingClientRect().#{side})")
    end

    it 'grows and shrinks as the user types' do
      top      = offset('below', 'y')
      textarea = session.find('#t')

      textarea.send_keys 'hello'
      expect(size('t')).to eq([48, 22])
      expect(offset('after', 'x')).to eq(48)

      textarea.send_keys :enter, 'ab'
      expect(size('t')).to eq([48, 44])
      expect(offset('below', 'y')).to eq(top + 22)

      textarea.set 'x'
      expect(size('t')).to eq([10, 22])
      expect(offset('below', 'y')).to eq(top)

      session.find('#i').send_keys 'abc'
      expect(size('i')).to eq([29, 22])
      session.find('#i').send_keys :backspace
      expect(size('i')).to eq([19, 22])
    end

    it 'follows what script sets' do
      session.execute_script "t.placeholder = i.placeholder = 'abcdef'"
      expect([size('t'), size('i')]).to eq([[58, 22], [58, 22]])
      session.execute_script "t.value = i.value = 'ab'"
      expect([size('t'), size('i')]).to eq([[19, 22], [19, 22]])
      session.execute_script "t.value = i.value = ''; t.placeholder = i.placeholder = ''"
      expect([size('t'), size('i')]).to eq([[1, 22], [1, 22]])
    end

    it 'follows the chosen option' do
      expect(size('s')).to eq([10, 22])
      session.find('#s').select 'abcd'
      expect(size('s')).to eq([38, 22])
      session.execute_script "s.options[1].textContent = 'ab'"
      expect(size('s')).to eq([19, 22])
    end
  end
end
