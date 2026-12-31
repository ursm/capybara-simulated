# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/engine_global'

# A key's caret move reads the laid-out text only where it moves by the text's lines — an editing host's or a
# textarea's Home / End, Up / Down (caret_moves.rs `TEXT_WANTED`): Home / End in an input is an edit of its value, and
# Control+Home / End's edge is no line's, so neither lays the page out. Laying it out for every move was ~13 ms a key on
# a 3000-paragraph page.
RSpec.describe 'a caret move that reads no line', engine_global: true do
  it 'lays nothing out' do
    paragraphs = Array.new(300) {|i| "<p>paragraph #{i}</p>" }.join
    html = %(<!DOCTYPE html><meta charset="utf-8"><input id=i value="abc"><textarea id=t>one\ntwo</textarea><div id=e contenteditable>edit me</div>#{paragraphs})
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    # (…the page dirtied as the key goes down: what the driver lays out to scroll the element into view first is laid out)
    s.execute_script("addEventListener('keydown', () => document.body.append(document.createElement('p')), true)")
    passes = ->(element, *keys) {
      s.evaluate_script('document.body.offsetHeight')
      before = s.evaluate_script('RustyRacer.steps.layoutPasses()')
      element.send_keys(*keys)
      s.evaluate_script('RustyRacer.steps.layoutPasses()') - before
    }
    input = s.find('#i')
    input.send_keys(:end)
    moves = [:home, :end, :up, :down].map {|key| passes.call(input, key) }
    textarea = s.find('#t')
    textarea.send_keys(:end)
    edges = [:home, :end].map {|key| passes.call(textarea, [:control, key]) }
    by_line = passes.call(textarea, :home)
    textarea.send_keys(:end)
    # (…focused with no pointer on it, which looks at what is under it as the page is rendered)
    host = s.find('#e')
    s.execute_script("document.getElementById('e').focus()")
    host_edges = [:home, :end].map {|key| passes.call(host, [:control, key]) }
    expect(by_line).to eq(1)
    expect([moves, edges, host_edges]).to eq([[0, 0, 0, 0], [0, 0], [0, 0]])
    expect(s.evaluate_script("[document.getElementById('i').selectionStart, document.getElementById('t').selectionStart]")).to eq([3, 7])
  end

  # (…its caret shown as the gesture ends: laid out at every key where the host was not all in view, which a long one never
  # is, 20 keys took ten times as long — and once more where it is off the screen, `focus()` having centred the host: shown
  # at the first key, before a listener of a later one takes away what it is in; and where the page is scrolled, in a rendering
  # update whose turn comes as they are typed, which not every gesture's typing has)
  it 'lays the page out once for the keys typed in an editor taller than the page' do
    {
      'paragraphs'     => '<p>paragraph</p>' * 60,
      'lines'          => 'line<br>' * 60,
      'one below view' => "<p style=\"margin-top:400px\">paragraph</p><p style=\"margin-top:300px\">paragraph</p>"
    }.each do |name, text|
      html = "<!DOCTYPE html><meta charset=\"utf-8\"><div id=e contenteditable>#{text}</div><i id=o></i><script>let n = 0; e.oninput = () => o.textContent = ++n</script>"
      s    = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
      s.visit '/'
      passes = ->(keys) {
        s.evaluate_script('document.body.offsetHeight')
        before = s.evaluate_script('RustyRacer.steps.layoutPasses()')
        s.driver.send_keys(*keys)
        s.evaluate_script('document.body.offsetHeight')
        s.evaluate_script('RustyRacer.steps.layoutPasses()') - before
      }
      gestures = [[*'a'..'t'], ['ab', :enter, 'cd'], [:enter, :backspace], [:backspace, 'x']]
      s.execute_script('e.focus()')
      expect(passes.call([*'a'..'t'])).to be <= 2, "off the screen, #{name}"
      expect(gestures.sum {|keys| passes.call(keys) }).to be_between(4, 6), "scrolled, #{name}"
      next if name == 'one below view'

      s.visit '/'
      s.execute_script('e.focus({preventScroll: true})')
      expect(gestures.map {|keys| passes.call(keys) }).to eq([1, 1, 1, 1]), "not scrolled, #{name}"
    end
  end
end
