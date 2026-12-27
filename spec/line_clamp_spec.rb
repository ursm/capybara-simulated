# frozen_string_literal: true
require 'capybara/simulated'
require 'rack'
require_relative 'support/session_teardown'
require_relative 'support/layout_golden'

# `-webkit-line-clamp` — the card text-clamp idiom `display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp:
# N` — as CSS Overflow 4 defines it (§5.1.1, §5.3, §5.3.1). The shorthand sets `continue: -webkit-legacy`, which "behaves
# identically to 'collapse', except that it only takes effect if the specified value of the 'display' property is
# '-webkit-box' or '-webkit-inline-box' and the value of the '-webkit-box-orient' property is 'vertical'"; such a box
# computes to `flow-root` / `inline-block` and is a LINE-CLAMP CONTAINER: an independent block formatting context whose
# clamp point is the first clamp opportunity after its Nth in-flow line box — the lines of a box establishing an
# independent formatting context not counted — and whose content after that point is visually suppressed: laid out where it
# would be, not painted, and left out of the automatic block size of the container and of every block container that holds
# the point. (Not out of the scrollable overflow area, which the spec says too: Chrome and Firefox both scroll the whole
# content, and a page's "Read more" asks `scrollHeight > clientHeight` of the clamped box.) Every page is laid out in
# 300px of 16px monospace, Chrome's lines 22 tall; Firefox's figures are its own fonts' (17px lines) and quoted in LINES
# where they are compared.
RSpec.describe 'line clamping' do
  LINE_CLAMP_TEXT = 'aa bb cc dd ee ff gg hh ii jj kk ll mm nn oo pp qq rr ss tt uu vv ww xx yy zz' # three lines in 300px
  LINE_CLAMP_STYLE = 'display:-webkit-box;-webkit-box-orient:vertical;-webkit-line-clamp:2'

  def page(body)
    html = %(<!doctype html><html><head><meta charset="utf-8"></head><body style="margin:0;font:16px monospace">#{body}</body></html>)
    Rack::Builder.new { run ->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] } }.to_app
  end

  def self.wrap(style, inner = LINE_CLAMP_TEXT) = %(<div style="width:300px"><div id="m" style="#{style}">#{inner}</div></div>)

  # [height, scrollHeight, clientHeight] of `#m`, and of the boxes `ids` name their [y, height] from `#m`'s top.
  def figures(body, ids = [])
    with_simulated_session(page(body)) do |s|
      s.visit '/'
      s.evaluate_script(<<~JS)
        (() => { const m = document.getElementById('m'), top = m.getBoundingClientRect().y;
                 const at = (id) => { const r = document.getElementById(id).getBoundingClientRect(); return [r.y - top, r.height]; };
                 return [[m.getBoundingClientRect().height, m.scrollHeight, m.clientHeight], ...#{ids.to_json}.map(at)]; })()
      JS
    end
  end

  # Each shape held to its golden — every box and line box on the page, the suppressed ones included, which are laid out
  # where they would be (a range over the clamped text still has its three lines, Chrome and Firefox).
  LINE_CLAMP_SHAPES = [
    wrap("#{LINE_CLAMP_STYLE};overflow:hidden"),
    wrap(LINE_CLAMP_STYLE),
    wrap("#{LINE_CLAMP_STYLE};overflow:hidden;padding:5px;border:2px solid"),
    wrap("#{LINE_CLAMP_STYLE};overflow:hidden", %(<div>aa</div><div id="b">#{LINE_CLAMP_TEXT}</div><div id="c">tail</div>)),
    wrap("#{LINE_CLAMP_STYLE};overflow:hidden", %(<p style="margin:10px 0">#{LINE_CLAMP_TEXT}</p>)),
    wrap("#{LINE_CLAMP_STYLE};overflow:hidden", '<span style="display:inline-block">aa<br>bb<br>cc</span> dd<br>ee<br>ff'),
    wrap("#{LINE_CLAMP_STYLE};overflow:hidden", '<div>aa<br>bb</div><div style="height:30px"></div>'),
    wrap("#{LINE_CLAMP_STYLE};-webkit-line-clamp:3", '<div style="height:30px"></div>aa<br>bb<br>cc<br>dd'),
    wrap("#{LINE_CLAMP_STYLE};overflow:hidden", 'aa<br>bb<div style="float:left;height:100px;width:20px"></div><br>cc'),
    %(<div style="width:300px">xx <div id="m" style="display:-webkit-inline-box;-webkit-box-orient:vertical;-webkit-line-clamp:2;overflow:hidden;width:100px">aa bb cc dd ee ff gg hh ii jj</div> yy</div>)
  ].freeze
  it 'lays each clamped shape out to its golden' do
    LINE_CLAMP_SHAPES.each do |body|
      expect_layout_golden(body, app: page(body))
    end
  end

  # The container's height ends at the clamp point, its content after it suppressed but still scrolled — [height,
  # scrollHeight, clientHeight], Chrome's figures, and Firefox's in its own lines but where noted.
  {
    # (Firefox 2 lines, 34)
    'clamps three lines to two' => [wrap("#{LINE_CLAMP_STYLE};overflow:hidden"), [44, 66, 44]],
    # …whatever its `overflow`: suppressed content is "treated as content hidden by 'overflow: clip'" (Firefox 34)
    'clamps whether or not it clips' => [wrap(LINE_CLAMP_STYLE), [44, 66, 44]],
    # …its padding and border around the two lines (Chrome 58)
    'keeps its own edges round the clamped lines' => [wrap("#{LINE_CLAMP_STYLE};overflow:hidden;padding:5px;border:2px solid"), [58, 76, 54]],
    # (…its last line's glyphs 1px past the 20px line box)
    'counts in its own line height' => [wrap("#{LINE_CLAMP_STYLE};overflow:hidden;line-height:20px"), [40, 61, 40]],
    'clamps to one line' => [wrap("#{LINE_CLAMP_STYLE};overflow:hidden;-webkit-line-clamp:1"), [22, 66, 22]],
    # …and no clamp point for content with fewer lines, nor with exactly N and nothing after them (§5.2: "there are no clamp
    # opportunities after it")
    'leaves fewer lines be' => [wrap("#{LINE_CLAMP_STYLE};-webkit-line-clamp:5", 'aa bb cc dd'), [22, 22, 22]],
    'leaves exactly N lines be' => [wrap(LINE_CLAMP_STYLE, '<div>aa<br>bb</div>'), [44, 44, 44]],
    # …a declared height is no automatic one (Chrome and Firefox 100)
    'leaves a declared height be' => [wrap("#{LINE_CLAMP_STYLE};overflow:hidden;height:100px"), [100, 100, 100]],
    # …and it is the DISPLAY the clamp asks for: `-webkit-box` with no `vertical` orient is a box of the legacy layout,
    # and a block — or a `flow-root` written as such — no line-clamp container at all (Chrome 66, Firefox three lines)
    'needs the vertical orient' => [wrap('display:-webkit-box;-webkit-line-clamp:2;overflow:hidden'), [66, 66, 66]],
    'needs the -webkit-box display' => [wrap('display:block;-webkit-box-orient:vertical;-webkit-line-clamp:2;overflow:hidden'), [66, 66, 66]],
    'does not take a flow-root' => [wrap('display:flow-root;-webkit-box-orient:vertical;-webkit-line-clamp:1;overflow:hidden', 'aa<br>bb'), [44, 44, 44]],
    # …nor does the inline one: an `inline-block` that clamps (Chrome 44 at x 28.81)
    'clamps a -webkit-inline-box' => [%(<div style="width:300px">xx <div id="m" style="display:-webkit-inline-box;-webkit-box-orient:vertical;-webkit-line-clamp:2;overflow:hidden;width:100px">aa bb cc dd ee ff gg hh ii jj</div> yy</div>), [44, 88, 44]],
    # The lines of an independent formatting context are not the container's (§5.2): an inline-block's three are one line
    # of the container, and a flex child's are none (Chrome 88 and 110; Firefox likewise in its lines)
    "skips an inline-block's lines" => [wrap("#{LINE_CLAMP_STYLE};overflow:hidden", '<span style="display:inline-block">aa<br>bb<br>cc</span> dd<br>ee<br>ff'), [88, 110, 88]],
    "skips a flex child's lines" => [wrap("#{LINE_CLAMP_STYLE};overflow:hidden", '<div style="display:flex">aa<br>bb<br>cc</div>dd<br>ee<br>ff'), [110, 132, 110]],
    'counts lines after a block' => [wrap("#{LINE_CLAMP_STYLE};-webkit-line-clamp:3", '<div style="height:30px"></div>aa<br>bb<br>cc<br>dd'), [96, 118, 96]],
    # A float after the clamp point is suppressed with the rest, and no float makes a line-clamp container taller (§5.3.1
    # "visually clipped to the … block-end content edge"), though it scrolls: Chrome 122, Firefox likewise (117).
    'leaves a float out' => [wrap("#{LINE_CLAMP_STYLE};overflow:hidden", 'aa<br>bb<div style="float:left;height:100px;width:20px"></div><br>cc'), [44, 122, 44]]
  }.each do |name, (body, want)|
    it name do
      expect(figures(body).first).to eq(want)
    end
  end

  # A block holding the clamp point ends there too, and a box after it is laid out after the clamped one — Chrome and Firefox
  # alike: `#b`'s three lines are cut to its first, and `#c` sits right under it.
  it 'ends every block holding the clamp point there' do
    body = self.class.wrap("#{LINE_CLAMP_STYLE};overflow:hidden", %(<div>aa</div><div id="b">#{LINE_CLAMP_TEXT}</div><div id="c">tail</div>))
    expect(figures(body, %w[b c])).to eq([[44, 88, 44], [22, 22], [44, 22]])
  end

  # The clamp opportunity between two block siblings counts (§5.3.1 "A point between two in-flow block-level sibling boxes"):
  # two lines then a 30px block is clamped to the two lines. Chrome 44; Firefox clamps only between line boxes and stays at
  # 64 (34 + 30) — the spec, and Chrome, decide it.
  it 'clamps between two blocks' do
    body = self.class.wrap("#{LINE_CLAMP_STYLE};overflow:hidden", '<div>aa<br>bb</div><div id="b" style="height:30px"></div>')
    expect(figures(body, %w[b])).to eq([[44, 74, 44], [44, 30]])
  end

  # The block holding the clamp point keeps its end margin: it is no suppressed box (§5.3.1 suppresses boxes and line boxes
  # AFTER the point), and the margin is inside the container, an independent formatting context. Firefox, 10 + 2 lines + 10;
  # Chrome drops the margin (54). The spec does not name a margin either way: a question recorded for the user.
  it "keeps the clamped block's end margin" do
    body = self.class.wrap("#{LINE_CLAMP_STYLE};overflow:hidden", %(<p id="b" style="margin:10px 0">#{LINE_CLAMP_TEXT}</p>))
    expect(figures(body, %w[b])).to eq([[64, 76, 64], [10, 44]])
  end

  # The suppressed content is scrollable overflow all the same — where §5.3 says it does "not … extend the scrollable
  # overflow area", Chrome and Firefox agree it does, and a page's "Read more" asks `scrollHeight > clientHeight`: a
  # clamped box scrolls the suppressed lines into view, down and across (a `nowrap` line and a wide block after the point),
  # and a suppressed box answers its place in the flow. [scrollHeight, scrollWidth, scrollTop scrolled to the end] of each,
  # and the suppressed span's top once scrolled — Chrome's figures; Firefox's alike in its own lines and advances.
  it 'scrolls all of the suppressed content' do
    style = "#{LINE_CLAMP_STYLE};width:300px;overflow:hidden"
    body = %(<div class="m" style="#{style}">aa<br>bb<br><span id="s">cc</span></div>) +
           %(<div class="m" style="#{style}">aa<br>bb<br><span style="white-space:nowrap">#{'c' * 50}</span></div>) +
           %(<div class="m" style="#{style}"><div>aa<br>bb</div><div style="width:500px;height:10px"></div></div>) +
           %(<div class="m" style="#{LINE_CLAMP_STYLE};width:300px;overflow:auto;height:30px">#{LINE_CLAMP_TEXT}</div>)
    with_simulated_session(page(body)) do |s|
      s.visit '/'
      expect(s.evaluate_script(<<~JS)).to eq([[66, 300, 22], [66, 480, 22], [54, 500, 10], [66, 300, 36], 22])
        (() => { const ms = [...document.querySelectorAll('.m')];
                 const got = ms.map((m) => { m.scrollTop = 1000; return [m.scrollHeight, m.scrollWidth, m.scrollTop]; });
                 return [...got, document.getElementById('s').getBoundingClientRect().y - ms[0].getBoundingClientRect().y]; })()
      JS
    end
  end

  # A line-clamp container's baselines leave the suppressed boxes out (§5.3.1 "except that visually suppressed boxes are not
  # taken into account"): a clamped `-webkit-inline-box` sits on the line by its SECOND line's baseline — of its own lines,
  # of two block children's, of a block's lines before a block it suppresses — and a clamped flex item gives its line its
  # first. Chrome's figures (`#x`'s top below the box's), all four; Firefox takes the third line of the block children.
  it 'takes its baselines from the lines before the clamp point' do
    inline = ->(n, inner) { %(<div style="width:300px"><span id="x#{n}">xx</span> <div id="m#{n}" style="display:-webkit-inline-box;-webkit-box-orient:vertical;-webkit-line-clamp:2;width:100px">#{inner}</div> yy</div>) }
    body = inline.call(1, 'aa bb cc dd ee ff gg hh ii jj') +
           inline.call(2, '<div>aa</div><div>bb</div><div>cc</div>') +
           inline.call(3, '<div>aa<br>bb<br>cc</div><div>dd</div>') +
           %(<div style="display:flex;align-items:baseline;width:300px"><span id="x4">xx</span><div id="m4" style="#{LINE_CLAMP_STYLE};width:100px">aa bb cc dd ee ff gg hh ii jj</div></div>)
    with_simulated_session(page(body)) do |s|
      s.visit '/'
      expect(s.evaluate_script(<<~JS)).to eq([22, 22, 22, 0])
        [1, 2, 3, 4].map((n) => document.getElementById(`x${n}`).getBoundingClientRect().y - document.getElementById(`m${n}`).getBoundingClientRect().y)
      JS
    end
  end

  # Suppressed content takes no hit: §5.3 treats it "as content hidden by 'overflow: clip'". Past the clamp point of a
  # container that does not clip, the point finds the box after it, as in Firefox 162 — a line whose glyphs' box starts above
  # it too (`tight`); Chrome 159 hits the suppressed span. What is NOT suppressed keeps its hit below the point: an
  # inline-block of the last line hanging past it, and a float before it (Chrome alike).
  it 'hits none of the suppressed content' do
    body = %(<div id="m" style="#{LINE_CLAMP_STYLE};width:300px"><span id="s">#{LINE_CLAMP_TEXT}</span></div><div id="after" style="height:50px"></div>) +
           %(<div id="n" style="#{LINE_CLAMP_STYLE};width:300px">aa<br>bb <span id="ib" style="display:inline-block;width:40px;height:20px;margin-bottom:-30px"></span><br>cc</div><div style="height:40px"></div>) +
           %(<div id="f" style="#{LINE_CLAMP_STYLE};width:300px;height:100px"><div id="fl" style="float:left;width:20px;height:80px"></div>aa bb cc<br>dd<br>ee</div>) +
           %(<div id="t" style="#{LINE_CLAMP_STYLE};width:300px;line-height:16px">aa<br>bb<br><span id="cc">cc</span></div><div id="tight" style="height:40px"></div>)
    with_simulated_session(page(body)) do |s|
      s.visit '/'
      expect(s.evaluate_script(<<~JS)).to eq(%w[s after ib fl tight])
        (() => { const at = (id, dx, dy) => { const r = document.getElementById(id).getBoundingClientRect(); return document.elementFromPoint(r.x + dx, r.y + dy).id; };
                 const ib = document.getElementById('ib').getBoundingClientRect();
                 return [at('m', 10, 10), at('m', 10, 50), document.elementFromPoint(ib.x + 5, ib.bottom - 3).id, at('f', 5, 60), at('cc', 5, 8)]; })()
      JS
    end
  end

  # …and through the blocks of its flow: the lines of the block holding the clamp point are suppressed past it, a block
  # after it is, whole, and so is a float after it — of a later line, or after the block holding it — and an inline-block
  # or a float of the text after that block (§5.3.1 "any in-flow or floating boxes that follow the clamp point"); the
  # lines of an inline-block on a line before it are no lines of the container's flow, and keep their hit below it.
  # Chrome hits all but the floats after a block, which neither engine hits; Firefox (Playwright's build) hits the same
  # but the inline-block's lines.
  it 'hits none of the suppressed content of its blocks' do
    float = ->(id) { %(<div id="#{id}" style="float:left;width:40px;height:40px"></div>) }
    body = %(<div id="a" style="#{LINE_CLAMP_STYLE};width:300px"><div>aa</div><div><span id="as">bb<br>cc<br>dd</span></div></div><div style="height:60px"></div>) +
           %(<div id="f1" style="#{LINE_CLAMP_STYLE};width:300px">aa<br>bb<br>cc#{float.call('g1')}</div><div style="height:60px"></div>) +
           %(<div id="f2" style="#{LINE_CLAMP_STYLE};width:300px"><div>aa<br>bb<br>cc</div>#{float.call('g2')}<div>dd</div></div><div style="height:60px"></div>) +
           %(<div id="f3" style="#{LINE_CLAMP_STYLE};width:300px"><div>aa<br>bb<br>cc</div>#{float.call('g3')}</div><div style="height:60px"></div>) +
           %(<div style="#{LINE_CLAMP_STYLE};width:300px"><div>aa<br>bb</div>dd <span id="x1" style="display:inline-block;width:40px;height:20px"></span> ee) +
           %(<span id="y1" style="float:right;width:40px;height:20px"></span></div><div style="height:60px"></div>) +
           %(<div id="b" style="#{LINE_CLAMP_STYLE};width:300px">aa<br>bb <span style="display:inline-block;width:60px;vertical-align:top"><span id="bs">xx<br>yy<br>zz</span></span><br>cc</div><div style="height:60px"></div>) +
           %(<div id="c" style="#{LINE_CLAMP_STYLE};width:300px"><div>aa</div><div>bb</div><div id="cb">cc</div></div><div style="height:60px"></div>)
    with_simulated_session(page(body)) do |s|
      s.visit '/'
      expect(s.evaluate_script(<<~JS)).to eq(['as', '', 'bs', 'bs', '', '', '', '', '', ''])
        (() => { const at = (id, dx, dy) => { const r = document.getElementById(id).getBoundingClientRect(); return document.elementFromPoint(r.x + dx, r.y + dy).id; };
                 return [at('a', 5, 30), at('a', 5, 50), at('b', 40, 30), at('b', 40, 50), at('c', 5, 50), at('g1', 5, 5), at('g2', 5, 5), at('g3', 5, 5), at('x1', 5, 5), at('y1', 5, 5)]; })()
      JS
    end
  end

  # The style engine's half (§5.3): a `-webkit-box` / `-webkit-inline-box` with a clamp and a vertical orient COMPUTES to
  # `flow-root` / `inline-block` — a float, blockified, too — and keeps its display without either. Chrome's and Firefox's
  # answers, every one.
  it 'computes the display of a line-clamp container' do
    with_simulated_session(page('')) do |s|
      s.visit '/'
      expect(s.evaluate_script(<<~JS)).to eq(%w[-webkit-box -webkit-inline-box -webkit-box -webkit-box flow-root inline-block -webkit-box block flow-root flow-root])
        ['display:-webkit-box', 'display:-webkit-inline-box', 'display:-webkit-box;-webkit-box-orient:vertical',
         'display:-webkit-box;-webkit-line-clamp:2', 'display:-webkit-box;-webkit-box-orient:vertical;-webkit-line-clamp:2',
         'display:-webkit-inline-box;-webkit-box-orient:vertical;-webkit-line-clamp:2',
         'display:-webkit-box;-webkit-box-orient:vertical;-webkit-line-clamp:none',
         'display:block;-webkit-box-orient:vertical;-webkit-line-clamp:2',
         'display:-webkit-box;-webkit-box-orient:vertical;-webkit-line-clamp:2;float:left',
         'display:-webkit-box;-webkit-box-orient:block-axis;-webkit-line-clamp:2'].map((css) => {
          const d = document.createElement('div'); d.style.cssText = css; document.body.append(d);
          const v = getComputedStyle(d).display; d.remove(); return v; })
      JS
    end
  end

  # A line of nothing but its strut counts where it is a line box. The one an empty editing host keeps for its caret is none
  # (Chrome, Firefox), the one of the summary a `<details>` lacks is (Chrome, Firefox). An empty list item's, for the marker
  # outside it, the engines part on — Chrome counts it, Firefox doesn't: CSS Lists 3 §3.1 has such a marker "in some cases …
  # cause the creation of a new line box", and what that makes is a line box like any other.
  {
    '<div contenteditable></div><div>aa</div><div>bb</div>'          => [2, 3],
    'aa<div contenteditable></div>bb<br>cc'                          => [1, 3],
    '<details open><div>aa</div><div>bb</div></details>'             => [1, 2],
    '<ul style="margin:0"><li></li><li>a</li><li>b</li></ul>'        => [1, 2],
    '<ul style="margin:0"><li contenteditable></li><li>a</li></ul>'  => [1, 2],
    '<textarea rows=1 style="display:block;height:22px;padding:0;border:0;margin:0"></textarea>aa<br>bb' => [2, 3]
  }.each do |content, lines|
    it "clamps #{content.gsub(/ style="[^"]*"/, '')} after #{lines.join(' and ')} lines" do
      heights = [1, 2].map {|n|
        figures(%(<div id="m" style="#{LINE_CLAMP_STYLE};-webkit-line-clamp:#{n};overflow:hidden;line-height:22px">#{content}</div>)).first.first
      }
      expect(heights).to eq(lines.map {|n| n * 22 })
    end
  end

  # The legacy box properties are properties of their own, under the `-webkit-` names the Compat Standard gives them (§3.4.4)
  # and Chrome serializes — not mappings onto the flexbox properties ("known to not be web compatible", and CSS Overflow 4
  # reads `-webkit-box-orient`'s own value). Their grammar is Firefox's where the engines part: `inline-axis` /
  # `block-axis` are parse-time spellings of `horizontal` / `vertical` (Chrome keeps the specified keyword), a negative
  # `-webkit-box-flex` is invalid (Chrome takes it) and a `-webkit-box-ordinal-group` of 0 valid (Chrome refuses it).
  it 'parses the legacy box properties' do
    with_simulated_session(page('')) do |s|
      s.visit '/'
      got = s.evaluate_script(<<~JS)
        (() => { const V = (p, v) => { const d = document.createElement('div'); d.style.setProperty(p, v); document.body.append(d);
                                       const r = [d.style.getPropertyValue(p), getComputedStyle(d).getPropertyValue(p)]; d.remove(); return r; };
                 const s = document.createElement('div').style;
                 return [V('-webkit-box-orient', 'inline-axis'), V('-webkit-box-orient', 'block-axis'), V('-webkit-box-orient', 'vertical'),
                         V('-webkit-box-flex', '1.5'), V('-webkit-box-flex', '-1'), V('-webkit-box-ordinal-group', '0'),
                         V('-webkit-box-ordinal-group', '3'), V('-webkit-box-pack', 'justify'), V('-webkit-box-align', 'baseline'),
                         V('-webkit-box-direction', 'reverse'), V('-webkit-line-clamp', '0'), V('-webkit-line-clamp', '3'),
                         ['webkitBoxOrient' in s, 'MozBoxOrient' in s, CSS.supports('-moz-box-orient', 'vertical'), CSS.supports('-webkit-box-orient', 'vertical')],
                         (() => { const d = document.createElement('div'); d.style.cssText = '-webkit-box-orient:vertical;-webkit-box-flex:1;-webkit-line-clamp:2'; return d.style.cssText; })()]; })()
      JS
      expect(got).to eq([
        %w[horizontal horizontal], %w[vertical vertical], %w[vertical vertical],
        %w[1.5 1.5], ['', '0'], %w[0 0],
        %w[3 3], %w[justify justify], %w[baseline baseline],
        %w[reverse reverse], ['', 'none'], %w[3 3],
        [true, false, false, true],
        '-webkit-box-orient: vertical; -webkit-box-flex: 1; -webkit-line-clamp: 2;'
      ])
    end
  end
end
