# frozen_string_literal: true

require 'capybara/simulated'
require 'cgi'
require_relative 'support/session_teardown'
require_relative 'support/engine_global'

# A range slid by the pointer (pointer.rs `slide_step`): a press on its track brings its thumb there, the thumb follows the
# pointer until the release, wherever that is, with an `input` for each value, and the release commits it with one `change`.
# The figures are Chrome 159's, whose thumb is 16px (Firefox 162's are one off at most, its thumb being 20px); where the two
# part is said (2026-12-31).
RSpec.describe 'A range slid by the pointer', :engine_global do
  # What happens to the range as the pointer goes through `steps`: a point it moves to, from the corner of the range's box, or
  # what its button does.
  def slide(*steps, attributes: 'value=50', style: '', beside: '', before: '')
    html = <<~HTML
      <!DOCTYPE html><meta charset=utf-8>
      <style>body{margin:0}#around{position:absolute;left:0;top:0;width:500px;height:400px}
        #range{position:absolute;left:100px;top:100px;margin:0;width:200px;height:20px;#{style}}</style>
      <div id=around>some text</div><input type=range id=range #{attributes}>#{beside}
      <script>
        const range = document.getElementById('range'), log = [];
        for (const type of ['pointerdown', 'mousedown', 'focus', 'input', 'mousemove', 'mouseup', 'change', 'click', 'blur', 'dragstart'])
          document.addEventListener(type, (e) => log.push(type + (type === 'input' || type === 'change' ? ' ' + range.value : '') + (e.target === range ? '' : '@' + e.target.id)), true);
        #{before}
      </script>
    HTML
    @session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    @session.visit '/'
    @session.evaluate_script(<<~JS)
      (() => {
        let at = [0, 0];
        for (const step of #{steps.to_json}) {
          if (step === 'press' || step === 'release') RustyRacer.steps.pointerAction(step === 'press' ? 2 : 4, over(), ...at, 0, {});
          else { at = [step[0] + 100, step[1] + 100]; RustyRacer.steps.pointerAction(1, over(), ...at, 0, {}); }
        }
        function over() { return document.elementFromPoint(...at); }
        return log;
      })()
    JS
  end
  def value_at(x, y = 10, **options) = slide([x, y], 'press', 'release', **options).grep(/change/).join

  it 'goes where its track is pressed, before the focus, and changes at the release' do
    expect(slide([150, 10], 'press', 'release')).to eq(['mousemove', 'pointerdown', 'mousedown', 'input 77', 'focus', 'mouseup', 'change 77', 'click'])
    expect([1, 10, 20, 50, 112, 180, 192, 199].map {|x| value_at(x) }).to eq(['change 0', 'change 1', 'change 7', 'change 23', 'change 57', 'change 93', 'change 100', 'change 100'])
  end

  # (…Firefox's goes to 53: it brings the middle of its thumb to the press)
  it 'stays where it is as its thumb is pressed' do
    expect(slide([105, 10], 'press', 'release')).to eq(%w[mousemove pointerdown mousedown focus mouseup click])
  end

  it 'follows the pointer until the release, outside it too, whose events are its own' do
    expect(slide([100, 10], 'press', [150, 60], [60, 90], 'release', [60, 90])).to eq(
      ['mousemove', 'pointerdown', 'mousedown', 'focus', 'mousemove', 'input 77', 'mousemove', 'input 28', 'mouseup', 'change 28', 'click', 'mousemove@around']
    )
  end

  it 'has no change where it is let go of at the value it had' do
    expect(slide([100, 10], 'press', [150, 10], [100, 10], 'release').grep(/input|change/)).to eq(['input 77', 'input 50'])
    @session.execute_script('range.blur()')
    expect(@session.evaluate_script('log.at(-1)')).to eq('blur')
  end

  it 'has one change, though its listener takes the focus away' do
    expect(slide([150, 10], 'press', 'release', before: 'range.onchange = () => range.blur();').grep(/change|blur/)).to eq(['change 77', 'blur'])
  end

  it 'follows the pointer over a frame, whose document hears nothing of it' do
    frame = '<iframe style="position:absolute;left:240px;top:0;width:200px;height:200px;border:0" srcdoc="<!DOCTYPE html>"></iframe>'
    heard = "window.onload = () => { for (const type of ['mousemove', 'mouseup', 'click']) frames[0].addEventListener(type, () => log.push('frame ' + type)); };"
    log   = slide([100, 10], 'press', [150, 60], 'release', beside: frame, before: heard)
    expect(log.last(6)).to eq(['focus', 'mousemove', 'input 77', 'mouseup', 'change 77', 'click'])
  end

  it 'lets go of the pointer as its frame is gone' do
    frame = %(<!DOCTYPE html><style>body{margin:0}input{margin:0;width:200px}</style><input type=range oninput="parent.document.querySelector('iframe').remove()">)
    html  = %(<!DOCTYPE html><meta charset=utf-8><button onclick="document.title = 'clicked'">x</button><iframe srcdoc="#{CGI.escapeHTML(frame)}"></iframe>)
    page  = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    page.visit '/'
    page.within_frame(page.find('iframe')) { page.find('input').click(x: 180, y: 5) }
    expect(page).to have_no_css('iframe')
    page.find('button').click
    expect(page.title).to eq('clicked')
  end

  it 'has the values its attributes allow, along its line' do
    expect(value_at(150, attributes: 'min=3 max=50 step=7 value=10')).to eq('change 38')
    expect(value_at(60, attributes: 'min=-10 max=10 step=0.5 value=0')).to eq('change -4.5')
    expect(value_at(50, attributes: 'min=10 max=5')).to eq('')
    expect(value_at(50, attributes: 'dir=rtl')).to eq('change 77')
    upright = 'width:20px;height:200px;writing-mode:vertical-lr'
    expect(value_at(10, 50, style: upright)).to eq('change 23')
    expect(value_at(10, 50, style: "#{upright};direction:rtl")).to eq('change 77')
    expect(value_at(100, 60, style: 'transform:rotate(90deg)')).to eq('change 77')
    expect(value_at(150, style: 'transform:scale(2)')).to eq('change 64')
    expect(value_at(150, style: 'zoom:2;left:50px;top:50px')).to eq('change 36')
    # (…Firefox's 22, its track under the padding too)
    expect(value_at(50, style: 'padding:0 30px;box-sizing:border-box')).to eq('change 10')
  end

  it 'has the thumb the page gives it, as wide as that is' do
    thumb = ->(declarations, x = 60, y = 10, style: 'appearance:none') {
      css = "#range::-webkit-slider-thumb{#{declarations}}"
      value_at(x, y, attributes: 'value=90', style:, beside: "<style>#{css}</style>")
    }
    expect(thumb.('appearance:none;width:40px;height:20px')).to eq('change 25')
    expect(thumb.('appearance:none;width:40px;height:20px', style: '')).to eq('change 25')
    expect(thumb.('appearance:none;width:20%;height:20px')).to eq('change 25')
    expect(thumb.('appearance:none;width:80px;max-width:40px;height:20px')).to eq('change 25')
    expect(thumb.('appearance:none;width:30px;border:5px solid;height:20px;box-sizing:content-box')).to eq('change 25')
    upright = 'appearance:none;width:20px;height:200px;writing-mode:vertical-lr'
    expect(thumb.('appearance:none;width:20px;height:40px', 10, 60, style: upright)).to eq('change 25')
    # (…Firefox takes its size whatever its `appearance`)
    expect(thumb.('width:40px;height:20px')).to eq('change 28')
    expect(thumb.('appearance:none;width:max-content;padding:0 20px;height:20px')).to eq('change 25')
    # (…as it is before the press makes the range `:active`)
    active = '<style>#range::-webkit-slider-thumb{appearance:none;width:40px}#range:active::-webkit-slider-thumb{width:80px}</style>'
    expect(value_at(60, attributes: 'value=90', style: 'appearance:none', beside: active)).to eq('change 25')
    # (…one with no width of its own takes the whole of the track, and so the press)
    expect(thumb.('appearance:none;height:20px')).to eq('')
  end

  it 'writes its values to 15 digits, a whole one with all of its, and the greatest with an exponent' do
    expect(value_at(75, attributes: 'step=any max=1 value=0')).to eq('change 0.364130434782609')
    expect(value_at(100, attributes: 'max=1e21 value=0')).to eq('change 5e+20')
    set = ->(value) { @session.evaluate_script("(range.max = '1e21', range.step = 'any', range.valueAsNumber = #{value}, range.value)") }
    numbers = {'1 / 3' => '0.333333333333333', '0.1 + 0.2' => '0.3', '1e-7' => '1e-7', '1234567890123456' => '1234567890123456', '1e18' => '1e+18'}
    expect(numbers.keys.to_h {|number| [number, set.(number)] }).to eq(numbers)
    # (…on the grid of its step too)
    expect(@session.evaluate_script("(range.step = 1, range.valueAsNumber = 1234567890123456, range.value)")).to eq('1234567890123456')
  end

  # (…what is told of its value, and where Firefox's click goes, are the engines' own)
  it 'has no click once a listener has made a text field of it' do
    %w[mousedown input].each do |type|
      log = slide([150, 10], 'press', 'release', before: "range.on#{type} = () => { range.type = 'text'; };")
      expect(log.grep(/focus|mouseup|click/)).to eq(%w[focus mouseup])
    end
  end

  it 'has no focus once its `input` listener has moved it' do
    log = slide([150, 10], 'press', 'release', before: 'range.oninput = () => document.body.append(range);')
    expect(log.grep(/input|focus|change/)).to eq(['input 77', 'change 77'])
  end

  it 'is not slid by a press the page prevents, another button, or once it is disabled' do
    canceled = ->(type) { "range.addEventListener('#{type}', (e) => e.preventDefault());" }
    %w[pointerdown mousedown].each do |type|
      expect(slide([150, 10], 'press', [50, 10], 'release', before: canceled.(type)).grep(/input|change/)).to eq([])
    end
    # (…Firefox's catches up at the release)
    expect(slide([150, 10], 'press', [50, 10], 'release', before: canceled.('mousemove')).grep(/input|change/)).to eq(['input 77', 'change 77'])
    expect(slide([150, 10], 'press', 'release', attributes: 'disabled').grep(/input|change/)).to eq([])
    expect(slide([150, 10], 'press', [50, 10], 'release', before: 'range.oninput = () => { range.disabled = true; };').grep(/input|mouseup|change/)).to eq(['input 77'])
    expect(slide([150, 10], 'press', [50, 10], 'release', before: 'range.oninput = () => range.remove();').grep(/input|mouse|change/)).to eq(['mousemove', 'mousedown', 'input 77', 'mousemove@around', 'mouseup@around'])
  end

  it 'is let go of once a listener leaves it no box, and not where it hides it' do
    hide = ->(type, how) { "range.on#{type} = () => { range.style.#{how}; };" }
    expect(slide([150, 10], 'press', [50, 10], 'release', before: hide.('mousedown', "display = 'none'"))).to eq(
      %w[mousemove pointerdown mousedown mousemove@around mouseup@around click@]
    )
    expect(slide([150, 10], 'press', [50, 10], 'release', before: hide.('input', "display = 'none'")).grep(/input|change|click/)).to eq(['input 77', 'click@'])
    expect(slide([150, 10], 'press', [50, 10], 'release', before: hide.('input', "visibility = 'hidden'")).grep(/input|change/)).to eq(['input 77', 'input 23', 'change 23'])
  end

  it 'has its change where the release disables it, and none of a value the pointer did not give it' do
    expect(slide([150, 10], 'press', 'release', before: 'range.onmouseup = () => { range.disabled = true; };').grep(/change/)).to eq(['change 77'])
    # (…Firefox slides it at the release again)
    expect(slide([100, 10], 'press', 'release', before: 'range.onmouseup = () => { range.value = 20; };').grep(/change/)).to eq([])
  end

  # (…its `mousedown` at what held that)
  it 'is not slid where a listener of the press takes away what was over it' do
    cover = '<div id=cover style="position:absolute;left:100px;top:100px;width:200px;height:20px"></div>'
    log   = slide([150, 10], 'press', 'release', beside: cover, before: "document.addEventListener('pointerdown', () => document.getElementById('cover').remove());")
    expect(log.grep(/input|change/)).to eq([])
  end

  it 'has its change where a drag of what it is in begins, once that has' do
    log = slide([50, 10], 'press', [150, 10], 'release', before: 'document.body.draggable = true;')
    expect(log.grep(/input|change|drag/)).to eq(['input 23', 'input 77', 'dragstart@', 'change 77'])
  end

  it 'is slid amid what is selected, which is not dragged' do
    log = slide([100, 10], 'press', [150, 10], 'release', before: 'getSelection().selectAllChildren(document.body);')
    expect(log.grep(/input|drag|change/)).to eq(['input 77', 'change 77'])
  end
end
