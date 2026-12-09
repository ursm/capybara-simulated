# frozen_string_literal: true

require 'capybara/simulated'
require 'json'
require_relative 'support/session_teardown'
require_relative 'support/layout_measure'

# `ch` and `ex` are FONT metrics, not fractions of the font size: `1ch` is the
# advance of the font's `0` and `1ex` its x-height. Both used to answer a flat
# 0.5em — which is only what the spec says to fall back to when the metric can't
# be read — so `width: 60ch` came out 480px where Chrome renders 534, and the
# engine had the numbers all along (it measures runs from the same font file).
#
# The figures are asserted as RELATIONS to text measured in the page, not as the
# pixels Chrome printed: those depend on which face fontconfig serves. For the
# record, Chrome 151 on this box (16px Arial → Liberation Sans): 1ch = 8.891,
# 1ex = 8.453; Liberation Serif 1ch = 8, 1ex = 7.344; the monospace default
# 1ch = 9.6.
#
# These are LAYOUT assertions. `getComputedStyle().width` doesn't report a
# font-relative length in px yet — it answers `10ch`, and `10em` and `50%` and
# `auto` the same way, where Chrome resolves all four (CSSOM's resolved value is
# the USED value for width/height). That gap is older and wider than this unit,
# and belongs to its own increment.
RSpec.describe 'font-relative units' do
  include LayoutMeasure

  # A `ch` is defined as the advance of `0`, so ten of them are exactly as wide as
  # the string "0000000000" set in the same font — which is how a page uses the
  # unit (`width: 60ch` to hold sixty digits).
  it 'measures ch as the advance of the font zero' do
    body = <<~HTML
      <div id="ten" style="width:10ch"></div>
      <div id="one" style="width:1ch"></div>
    HTML
    boxes, text = measure(body, ['#ten', '#one'], probes: ['0000000000'], style: 'margin:0;font:16px Arial')
    ten, one = boxes
    expect(ten[2].round(3)).to eq(text['0000000000'].round(3))
    expect((one[2] * 10).round(3)).to eq(ten[2].round(3))
  end

  # …and it follows the FONT, not the size: each family answers with its own `0`.
  # The equalities hold in ANY environment — a box with no usable font metrics
  # estimates the run and the unit from the same figure, which is the point of
  # `build_font_advance_table` refusing a table it got nothing out of.
  it 'reads ch from whichever font the element resolves to' do
    body = <<~HTML
      <div id="sans" style="font-family:Arial;width:10ch"></div>
      <div id="serif" style="font-family:'Liberation Serif',serif;width:10ch"></div>
      <div id="mono" style="font-family:monospace;width:10ch"></div>
      <span id="p-sans" style="white-space:pre;font-family:Arial">0000000000</span>
      <span id="p-serif" style="white-space:pre;font-family:'Liberation Serif',serif">0000000000</span>
      <span id="p-mono" style="white-space:pre;font-family:monospace">0000000000</span>
    HTML
    boxes, = measure(body, ['#sans', '#serif', '#mono', '#p-sans', '#p-serif', '#p-mono'], style: 'margin:0;font-size:16px')
    sans, serif, mono, p_sans, p_serif, p_mono = boxes
    expect(sans[2].round(3)).to eq(p_sans[2].round(3))
    expect(serif[2].round(3)).to eq(p_serif[2].round(3))
    expect(mono[2].round(3)).to eq(p_mono[2].round(3))

    # …and where the faces DO resolve, they differ — without that the equalities
    # above would also hold for the flat 0.5em this replaced. Skipped rather than
    # weakened on a box with no font metrics (a CI image without fontconfig): every
    # family estimates 8px per character there, so there is nothing to tell apart.
    widths = [sans[2], serif[2], mono[2]]
    skip 'no font metrics on this box — every family falls back to the estimate' if widths.uniq == [FALLBACK_10CH_PX]

    expect(widths.uniq.size).to be > 1
  end

  # 10ch of the 0.5em fallback at the 16px these examples use.
  FALLBACK_10CH_PX = 80

  # `ex` is the x-height, which is smaller than the `0` advance in every face here
  # and — the point — is NOT half the font size.
  it 'measures ex as the font x-height rather than half the em' do
    body = <<~HTML
      <div id="ex" style="width:10ex"></div>
      <div id="ch" style="width:10ch"></div>
      <div id="em" style="width:10em"></div>
    HTML
    boxes, = measure(body, ['#ex', '#ch', '#em'], style: 'margin:0;font:16px Arial')
    ex, ch, em = boxes
    expect(em[2]).to eq(160)                      # 10em at 16px, by definition
    expect(ex[2]).to be_between(0.4 * em[2], 0.6 * em[2])
    # The x-height is under the `0` advance in every face — but only a box that HAS
    # the metrics can say so; without them both are the same 0.5em estimate.
    skip 'no font metrics on this box' if [ex[2], ch[2]] == [FALLBACK_10CH_PX, FALLBACK_10CH_PX]

    expect(ex[2]).not_to eq(em[2] / 2)            # …and not 10 * 8px
    expect(ex[2]).to be < ch[2]
  end

  # Both scale with the font size, which is what makes them useful in a shorthand
  # like `font: 32px/1 Arial`.
  it 'scales ch and ex with the font size' do
    body = <<~HTML
      <div style="font:16px Arial"><div id="small-ch" style="width:10ch"></div><div id="small-ex" style="width:10ex"></div></div>
      <div style="font:32px Arial"><div id="big-ch" style="width:10ch"></div><div id="big-ex" style="width:10ex"></div></div>
    HTML
    boxes, = measure(body, ['#small-ch', '#small-ex', '#big-ch', '#big-ex'], style: 'margin:0')
    small_ch, small_ex, big_ch, big_ex = boxes
    expect(big_ch[2].round(3)).to eq((small_ch[2] * 2).round(3))
    expect(big_ex[2].round(3)).to eq((small_ex[2] * 2).round(3))
  end

  # `lh` is the element's line height and `rlh` the root element's — and where that is `normal`, it is the line box's own
  # (walk.rs `normal_line_height`: the face's ascent, descent and line gap, each rounded at the size), not the 0 the style
  # engine used to compute for want of a font. The figures are Chrome 158's on this box (Arial → Liberation Sans, the
  # default serif → Liberation Serif, `monospace` → Liberation Mono). Firefox 162 reads other metrics for `normal`, a
  # pixel or so apart — with a face that has no line gap at 1.2em (Ahem 24) — and, for the default families, fontconfig's
  # Noto faces (the default `lh` 22); in its own faces its figures obey the same relations.
  context 'lh and rlh with a normal line height' do
    def lh_session(html)
      page = %(<!DOCTYPE html>#{html})
      simulated_session(->(env) {
        if env['PATH_INFO'] == '/ahem.ttf'
          [200, {'content-type' => 'font/ttf'}, [File.binread(File.expand_path('wpt/fonts/Ahem.ttf', __dir__))]]
        else
          [200, {'content-type' => 'text/html; charset=utf-8'}, [page]]
        end
      })
    end

    def widths(session, ids, property: 'width')
      JSON.parse(session.evaluate_script(<<~JS))
        JSON.stringify(#{ids.to_json}.map((id) => getComputedStyle(document.getElementById(id)).#{property}))
      JS
    end

    it 'resolves lh against the face its font resolves to' do
      s = lh_session(<<~HTML)
        <html><body style="margin:0">
        <div id="default" style="width:1lh"></div>
        <div id="sans" style="font:16px sans-serif;width:1lh"></div>
        <div id="arial" style="font:16px Arial;width:1lh"></div>
        <div id="bold" style="font:bold 16px Arial;width:1lh"></div>
        <div id="arial20" style="font:20px Arial;width:1lh"></div>
        <div id="cjk" style="font:16px 'Noto Sans CJK JP';width:1lh"></div>
        <div id="mono" style="font:13px monospace;width:1lh"></div>
        <div style="font:20px Arial"><div id="nested" style="font-size:30px;width:1lh"></div></div>
        <div style="font:20px Arial"><div id="calc" style="width:calc(1lh + 10px)"></div></div>
        <div style="width:200px;font:20px Arial"><div id="less" style="width:calc(100% - 1lh)"></div></div>
        <div id="line" style="font:16px Arial">x</div>
        </body></html>
      HTML
      s.visit '/'
      ids = %w[default sans arial bold arial20 cjk mono nested calc less]
      expect(ids.zip(widths(s, ids)).to_h).to eq(
        'default' => '18px',
        'sans'    => '18px',
        'arial'   => '18px',
        'bold'    => '18px',
        'arial20' => '23px',
        'cjk'     => '24px',
        'mono'    => '18px',
        'nested'  => '34px',
        'calc'    => '33px',
        'less'    => '177px'
      )
      # …which is the height of a line of its text, in any face
      expect(s.evaluate_script("document.getElementById('line').getBoundingClientRect().height")).to eq(18)
    end

    # A `font-size` in `lh` resolves against the PARENT's line height (Chrome 22, Firefox 26).
    it 'resolves a font-size in lh against the parent line height' do
      s = lh_session('<html><body><div style="font:10px Arial"><div id="t" style="font-size:2lh"></div></div></body></html>')
      s.visit '/'
      expect(widths(s, %w[t], property: 'fontSize')).to eq(%w[22px])
    end

    # `rlh` is the root's, wherever it is read — and the root's own `lh` and `rlh` are its own line height.
    it 'resolves rlh against the root line height' do
      s = lh_session(<<~HTML)
        <html style="font:20px 'Liberation Serif'"><body>
        <div id="a" style="width:1rlh"></div>
        <div id="b" style="font:30px Arial;width:2rlh"></div>
        <div id="c" style="width:calc(1rlh + 1lh)"></div>
        </body></html>
      HTML
      s.visit '/'
      expect(widths(s, %w[a b c])).to eq(%w[23px 46px 46px])

      s = lh_session('<html style="font:16px Arial;width:1lh;padding-left:2rlh"><body></body></html>')
      s.visit '/'
      style = JSON.parse(s.evaluate_script('JSON.stringify([getComputedStyle(document.documentElement).width, getComputedStyle(document.documentElement).paddingLeft])'))
      expect(style).to eq(%w[18px 36px])
    end

    # The root's line height is computed on every restyle of it, whether a style reads `rlh` or not — and one first read
    # after a layout told its face, or after the root's font changed, is the face's, not the stand-in it was computed
    # with before (Chrome 54 and 69; Firefox, in Noto Serif and its Arial, 66 and 72).
    it 'resolves an rlh first read after the page was laid out' do
      s = lh_session('<html><body style="margin:0;font:20px Arial"><p>text</p></body></html>')
      s.visit '/'
      got = s.evaluate_script(<<~JS)
        (() => {
          document.body.getBoundingClientRect();
          const d = document.createElement('div');
          d.style.width = '3rlh';
          document.body.append(d);
          const late = getComputedStyle(d).width;
          document.documentElement.style.font = '20px Arial';
          return [late, getComputedStyle(d).width];
        })()
      JS
      expect(got).to eq(%w[54px 69px])
    end

    # The root's pseudo-elements are styled with it, their own `lh` theirs (Chrome 36 and 23) — and an `rlh` read only in a
    # style no traversal computes, an undisplayed element's, is the root's all the same (Chrome 23).
    it "resolves lh in the root's pseudo-elements and rlh in an undisplayed element" do
      s = lh_session(<<~HTML)
        <html style="font:20px Arial"><head><style>
        html::before{content:'';display:block;width:2lh;font:16px 'Liberation Serif'}
        html::after{content:'x';display:block;width:1lh}
        </style></head><body><p>x</p><div hidden><div id="r" style="width:1rlh"></div></div></body></html>
      HTML
      s.visit '/'
      got = s.evaluate_script(<<~JS)
        [
          getComputedStyle(document.documentElement, '::before').width,
          getComputedStyle(document.documentElement, '::after').width,
          getComputedStyle(document.getElementById('r')).width
        ]
      JS
      expect(got).to eq(%w[36px 23px 23px])
    end

    # A style the layout has the engine compute as it walks — a `::placeholder`'s — resolves `lh` too (Chrome 15: the
    # 13.33px Arial of a text field). Its asking the faces the walk was reading hung the session.
    it 'resolves lh in a placeholder the layout computes' do
      s = lh_session(<<~HTML)
        <html><head><style>input::placeholder{letter-spacing:1lh;font-family:Arial}</style></head>
        <body><input id="i" placeholder="abc"></body></html>
      HTML
      s.visit '/'
      expect(s.evaluate_script("document.getElementById('i').offsetWidth")).to be > 0
      expect(s.evaluate_script("getComputedStyle(document.getElementById('i'), '::placeholder').letterSpacing")).to eq('15px')
    end

    # A media query's `lh` and `rlh` are the initial font's line height (18 → 1800px): a sheet's rule applies as
    # `matchMedia` says it does — a shadow root's too (Chrome: all of them).
    it 'evaluates lh and rlh in a media query by the initial font' do
      s = lh_session(<<~HTML)
        <html><head><style>
        #x{width:1px} @media (max-width:100lh){#x{width:5px}}
        #y{width:1px} @media (max-width:100rlh){#y{width:5px}}
        </style></head><body><div id="x"></div><div id="y"></div><div id="host"></div>
        <script>
          document.getElementById('host').attachShadow({mode: 'open'}).innerHTML =
            '<style>#z{width:1px} @media (max-width:100lh){#z{width:5px}}</style><div id="z"></div>';
        </script></body></html>
      HTML
      s.visit '/'
      expect(widths(s, %w[x y])).to eq(%w[5px 5px])
      expect(s.evaluate_script("getComputedStyle(document.getElementById('host').shadowRoot.getElementById('z')).width")).to eq('5px')
      expect(s.evaluate_script("matchMedia('(max-width: 100lh)').matches")).to be(true)
    end

    # A web font's own metrics, once it has loaded — the root's too (Ahem: an ascent of 0.8em and a descent of 0.2,
    # no line gap). (Chrome 20 / 20 and 60, from the fallback's 23 / 23 before the load — Liberation Serif at 20px;
    # Firefox keeps the fallback's 23 after the load.)
    it "resolves lh and rlh against a web font's metrics once it has loaded" do
      s = lh_session(<<~HTML)
        <html style="font:20px AhemTest, 'Liberation Serif'"><head>
        <style>@font-face{font-family:AhemTest;src:url(/ahem.ttf)}</style></head>
        <body><div id="r" style="width:1rlh"></div><div id="l" style="width:1lh"></div></body></html>
      HTML
      s.visit '/'
      s.evaluate_async_script("document.fonts.load('20px AhemTest').then(() => arguments[0]())")
      expect(widths(s, %w[r l])).to eq(%w[20px 20px])
      late = s.evaluate_script(<<~JS)
        (() => {
          const d = document.createElement('div');
          d.style.width = '3rlh';
          document.body.append(d);
          return getComputedStyle(d).width;
        })()
      JS
      expect(late).to eq('60px')
    end
  end
end
