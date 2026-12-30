# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# CSSOM View's offsets (geometry.rs `offsets`): the offsetParent is found up the FLAT tree, skipping what a closed
# shadow tree hides, and is the containing block of absolutely positioned boxes — a transform or a filter makes one as
# much as a `position` does — and a fixed box's is only the ancestor that contains it. Every figure is Chrome's.
RSpec.describe 'offsets' do
  def offsets(body, script)
    html = %(<!DOCTYPE html><html><head><meta charset="utf-8"></head><body style="margin:8px;font:16px Arial">#{body}</body></html>)
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] })
    session.visit '/'
    session.evaluate_script(<<~JS)
      (() => {
        const show = (e) => [e.offsetParent && (e.offsetParent.id || e.offsetParent.tagName), e.offsetLeft, e.offsetTop, e.offsetWidth, e.offsetHeight];
        #{script}
      })()
    JS
  end

  it 'finds a positioned shadow host, and a positioned box in a closed tree for its slotted content' do
    got = offsets(
      '<div id="phost" style="position:relative;margin:10px;padding:4px"></div>' \
      '<div id="chost" style="position:relative;margin:10px"><span id="slotted" style="display:inline-block;width:5px;height:5px"></span></div>',
      <<~JS
        const sr = document.getElementById('phost').attachShadow({mode: 'open'});
        sr.innerHTML = '<div id="inner" style="margin:1px 1px">x</div>';
        document.getElementById('chost').attachShadow({mode: 'closed'}).innerHTML = '<div style="position:relative;padding:6px"><slot></slot></div>';
        return [show(sr.getElementById('inner')), show(document.getElementById('slotted'))];
      JS
    )
    expect(got).to eq([['phost', 5, 5, 978, 18], ['chost', 6, 15, 5, 5]])
  end

  it 'measures from the transformed or filtered ancestor that contains a box, past a positioned one for a fixed box' do
    got = offsets(
      '<div id="r6" style="transform:translateX(10px);padding:5px"><div id="fx" style="position:fixed;left:2px;top:0;width:5px;height:5px"></div>' \
      '<div id="ab" style="position:absolute;width:5px;height:5px"></div></div>' \
      '<div id="r7" style="filter:blur(0);padding:5px"><div style="position:relative;margin-left:3px"><div id="fx2" style="position:fixed;width:5px;height:5px"></div></div></div>',
      "return ['fx', 'ab', 'fx2'].map((id) => show(document.getElementById(id)));"
    )
    expect(got).to eq([['r6', 2, 0, 5, 5], ['r6', 5, 5, 5, 5], ['r7', 8, 5, 5, 5]])
  end

  # …and where what contains a fixed box is in a shadow tree it is slotted through, the next box round it is, as for any other,
  # where CSSOM View's answer is null: "The element is in a fixed position containing block, and ancestor is a containing block
  # for fixed-positioned descendants" is all that one hidden from it leaves (Chrome 159, Firefox 162, 2026-12-30).
  it 'finds the box round a fixed one contained in a shadow tree it is not in' do
    got = offsets(
      '<div id="cont" style="position:relative"><div id="host"><div id="fx" style="position:fixed;width:5px;height:5px"></div></div></div>',
      <<~JS
        document.getElementById('host').attachShadow({mode: 'open'}).innerHTML = '<div style="transform:translate(10px,10px)"><div style="position:fixed;padding:45px 0 0 85px"><slot></slot></div></div>';
        return show(document.getElementById('fx'));
      JS
    )
    expect(got).to eq(['cont', 85, 45, 5, 5])
  end

  # What CSSOM View reads off an element is in its own coordinate space, its zoom undone (CSS Viewport 1 §5): under `zoom: 2`
  # a 50px box with 5px padding and a 1px border is 62 to `offsetWidth`, 60 to `clientWidth` and `scrollWidth`, 8 from its
  # offsetParent's padding edge, 50px to `getComputedStyle` — and 124 to `getBoundingClientRect`, which is in the
  # viewport's; a zoomed scroller's scrolling area is its content's 120 x 200. Chrome and Firefox, but Firefox's line of
  # text is 30 tall where Chrome's is 31.
  it 'undoes a zoom' do
    got = offsets(
      '<div style="zoom:2;position:relative;padding:4px"><div id="a" style="width:50px;padding:5px;margin:4px;border:1px solid">x</div></div>' \
      '<div id="s" style="overflow:scroll;width:50px;height:50px;zoom:2"><div style="height:200px;width:120px"></div></div>',
      <<~JS
        const a = document.getElementById('a'), s = document.getElementById('s'), cs = getComputedStyle(a);
        return [
          show(a).slice(1), [a.clientWidth, a.clientLeft, a.scrollWidth, a.getBoundingClientRect().width],
          [cs.width, cs.paddingLeft, cs.marginTop], [s.scrollWidth, s.scrollHeight, s.offsetWidth]
        ];
      JS
    )
    expect(got).to eq([[8, 8, 62, 31], [60, 1, 60, 124], ['50px', '5px', '4px'], [120, 200, 50]])
  end

  # …and so is the rest of what is read off it: its origins, its transform and its `line-height` resolved, a length's
  # and a number's alike, what a ResizeObserver observes of it but its device pixels, and a scroller's offsets, which
  # reach its scrolling area's end (Chrome and Firefox, every figure).
  it 'undoes a zoom in its origins, its transform, its observed size and its scroll offsets' do
    html = '<!DOCTYPE html><meta charset="utf-8"><body style="margin:8px;font:16px Arial">' \
           '<div id="a" style="zoom:2;width:50px;height:20px;transform-origin:10px 4px 3px;perspective-origin:50% 6px;' \
           'transform:translate(10px,50%);line-height:15px;padding:1px">x</div>' \
           '<div id="n" style="zoom:2;line-height:1.5;font-size:10px">x</div>' \
           '<div id="t" style="zoom:2;overflow:scroll;width:50px;height:50px"><div style="height:200px;width:300px"></div></div>'
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] })
    session.visit '/'
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0], a = document.getElementById('a'), n = document.getElementById('n'), t = document.getElementById('t');
      new ResizeObserver((entries) => {
        const s = getComputedStyle(a), e = entries[0];
        t.scrollTop = 1e6;
        t.scrollLeft = 1e6;
        const end = [t.scrollTop, t.scrollLeft, t.scrollHeight, t.clientHeight];
        t.scrollTo(0, 40);
        t.scrollBy(0, 10);
        done([
          [s.transformOrigin, s.perspectiveOrigin, s.transform, s.lineHeight, getComputedStyle(n).lineHeight],
          [e.contentRect.width, e.borderBoxSize[0].inlineSize, e.devicePixelContentBoxSize[0].inlineSize], end, t.scrollTop
        ]);
      }).observe(a);
    JS
    expect(got).to eq([['10px 4px 3px', '26px 6px', 'matrix(1, 0, 0, 1, 10, 11)', '15px', '15px'], [50, 52, 100], [150, 250, 200, 50], 50])
  end

  # The body's own offsets are 0, whatever its margin puts it at ("the HTML body element").
  it 'puts the body at 0' do
    expect(offsets('<p>x</p>', 'return show(document.body).slice(0, 3);')).to eq([nil, 0, 0])
  end
end
