# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/raster'
require_relative 'support/session_teardown'
require_relative 'support/engine_global'

# A list item's `::marker` (CSS Lists 3 §3), and the tree-order state generated content reads — counters (§4) and the
# quote depth (CSS Generated Content 3 §2.3). The driver generated no marker box at all, so no screenshot showed a bullet
# or a number and an `inside` marker took no room; and a `counter()` / `counters()` rendered nothing.
#
# - An INSIDE marker is an inline box at the start of the item's first line: `1. ` (`decimal` and its `. ` suffix) moves
#   the content by its width — Chrome, 16px Liberation Serif: x 56 = 40 + 16; `start=10` 64; a `::marker` content of
#   `abc` 62.203.
# - An OUTSIDE marker takes no room. Chrome and Firefox put its end against the item's content edge on the start side,
#   on the item's first baseline, whatever the item's `text-indent` or `text-align` and however deep that first line is
#   (a block child's, a padded one's, a flex item's, a cell's) — CSS Lists 3 §3.5 leaves the place to the UA.
# - `disc` / `circle` / `square` are TEXT here, the symbol and a space (CSS Counter Styles 3 §6.1); Chrome and Firefox
#   use the latitude the spec gives them and draw a shape of their own size instead (an `inside` disc 22px wide in
#   Chrome's 16px serif, 15.4 in Firefox's, `• ` 9.6 here).
#
# Every x is a formula over runs measured on the same page.
RSpec.describe 'list markers and counters', engine_global: true do
  def page(body, css = '')
    session = simulated_session(->(_env) {
      [200, {'content-type' => 'text/html; charset=utf-8'}, [<<~HTML]]
        <!DOCTYPE html><html><head><meta charset="utf-8"><style>
          body { margin: 0; font: 16px monospace }
          ol, ul { margin: 0 }
          #{css}
        </style></head><body>#{body}<span id="__w" style="white-space:pre"></span></body></html>
      HTML
    })
    session.visit '/'
    session
  end

  def x_of(s, id) = s.evaluate_script("document.getElementById('#{id}').getBoundingClientRect().x")
  def width_of(s, id) = s.evaluate_script("document.getElementById('#{id}').getBoundingClientRect().width")

  def text_width(s, text)
    s.evaluate_script("(function () { var p = document.getElementById('__w'); p.textContent = #{text.to_json}; return p.getBoundingClientRect().width; })()")
  end

  describe 'an inside marker' do
    it 'takes the room of its decimal text and suffix' do
      s = page('<ol style="list-style-position:inside"><li><span id=a>a</span><li><span id=b>b</span></ol><ol style="list-style-position:inside" start=10><li><span id=c>c</span></ol>')
      expect(x_of(s, 'a')).to be_within(0.01).of(40 + text_width(s, '1. '))
      expect(x_of(s, 'b')).to be_within(0.01).of(40 + text_width(s, '2. '))
      expect(x_of(s, 'c')).to be_within(0.01).of(40 + text_width(s, '10. '))
    end

    it 'writes a symbol and a space for disc, circle and square' do
      s = page(%w[disc circle square].map {|t| %(<ul style="list-style:#{t} inside"><li><span id=#{t}>x</span></ul>) }.join)
      {'disc' => "\u2022 ", 'circle' => "\u25E6 ", 'square' => "\u25AA "}.each do |id, marker|
        expect(x_of(s, id)).to be_within(0.01).of(40 + text_width(s, marker))
      end
    end

    it 'writes its ::marker content, a string list-style-type, and none for none' do
      s = page('<ul style="list-style-position:inside"><li id=m><span id=a>a</span></ul><ul style="list-style:\'>> \' inside"><li><span id=b>b</span></ul><ul style="list-style:none inside"><li><span id=c>c</span></ul>',
               '#m::marker { content: "abc" }')
      expect(x_of(s, 'a')).to be_within(0.01).of(40 + text_width(s, 'abc'))
      expect(x_of(s, 'b')).to be_within(0.01).of(40 + text_width(s, '>> '))
      expect(x_of(s, 'c')).to eq(40)
    end

    it 'counts the predefined styles of an ol type, start and value' do
      s = page(<<~HTML)
        <ol type=i start=3 style="list-style-position:inside"><li><span id=a>a</span><li><span id=b>b</span></ol>
        <ol type=A start=26 style="list-style-position:inside"><li><span id=c>c</span><li><span id=d>d</span></ol>
        <ol style="list-style-position:inside"><li><span id=e>e</span><li value=20><span id=f>f</span><li><span id=g>g</span></ol>
      HTML
      {'a' => 'iii. ', 'b' => 'iv. ', 'c' => 'Z. ', 'd' => 'AA. ', 'e' => '1. ', 'f' => '20. ', 'g' => '21. '}.each do |id, marker|
        expect(x_of(s, id)).to be_within(0.01).of(40 + text_width(s, marker)), id
      end
    end

    # CSS Lists 3 §4.4.2: a reversed counter of no value of its own starts at its scope's increments, negated and summed,
    # and the last of them once more (Chrome: 3, 2, 1 — and 10 for the first of ten).
    it 'counts a reversed list down from its item count' do
      items = (1..10).map {|i| "<li><span id=r#{i}>x</span>" }.join
      s = page(%(<ol reversed style="list-style-position:inside">#{items}</ol><ol reversed start=5 style="list-style-position:inside"><li><span id=t>t</span></ol>))
      expect(x_of(s, 'r1')).to be_within(0.01).of(40 + text_width(s, '10. '))
      expect(x_of(s, 'r2')).to be_within(0.01).of(40 + text_width(s, '9. '))
      expect(x_of(s, 'r10')).to be_within(0.01).of(40 + text_width(s, '1. '))
      expect(x_of(s, 't')).to be_within(0.01).of(40 + text_width(s, '5. '))
    end

    # A disclosure triangle on a `<details>`'s summary (HTML's sheet: `list-style: disclosure-closed inside`).
    it 'opens a details summary with its disclosure marker' do
      s = page('<details id=d><summary><span id=a>a</span></summary>x</details>')
      expect(x_of(s, 'a')).to be_within(0.01).of(text_width(s, "\u25B8 "))
      s.execute_script("document.getElementById('d').open = true")
      expect(x_of(s, 'a')).to be_within(0.01).of(text_width(s, "\u25BE "))
    end
  end

  describe 'an outside marker' do
    it 'takes no room' do
      s = page('<ol><li><span id=a>a</span></ol><ul><li><span id=b>b</span></ul>')
      expect(x_of(s, 'a')).to eq(40)
      expect(x_of(s, 'b')).to eq(40)
    end

    # Chrome (`padding-left: 100px`, 16px monospace): `elementFromPoint(85, 8)` over the `1. ` answers the `li`.
    it 'answers its item for a hit over it' do
      s = page('<ol style="padding-left:100px"><li id=li>aa</li></ol>')
      expect(s.evaluate_script('document.elementFromPoint(85, 8).id')).to eq('li')
    end
  end

  # HTML §15.3.13: a fieldset whose display is a list item's behaves as a flow-root, which has no marker — the
  # `fieldset-list-item.html` reftest's "There should be no bullet points below".
  it 'gives a fieldset that is a list item no marker' do
    s = page('<fieldset style="display:list-item;list-style-position:inside;margin:0;padding:0;border:0"><span id=a>a</span></fieldset>')
    expect(x_of(s, 'a')).to eq(0)
  end

  # A rule that styles the marker alone changes nothing of its item's own style, so nothing of the item is stamped by
  # it but the marker's restyle itself.
  it 'follows a ::marker rule an ancestor\'s class turns on, and one a sheet inserts' do
    s = page('<ol style="list-style-position:inside"><li><span id=a>a</span></ol>', '.alt li::marker { content: "* " }')
    expect(x_of(s, 'a')).to be_within(0.01).of(40 + text_width(s, '1. '))
    s.execute_script("document.body.classList.add('alt')")
    expect(x_of(s, 'a')).to be_within(0.01).of(40 + text_width(s, '* '))
    s.execute_script("var st = document.createElement('style'); st.textContent = 'body.alt li::marker { content: \"****** \" }'; document.head.append(st)")
    expect(x_of(s, 'a')).to be_within(0.01).of(40 + text_width(s, '****** '))
  end

  it 'follows the first ::marker rule a page is given' do
    s = page('<ol style="list-style-position:inside"><li><span id=a>a</span></ol>')
    expect(x_of(s, 'a')).to be_within(0.01).of(40 + text_width(s, '1. '))
    s.execute_script("var st = document.createElement('style'); st.textContent = 'li::marker { content: \"* \" }'; document.head.append(st)")
    expect(x_of(s, 'a')).to be_within(0.01).of(40 + text_width(s, '* '))
  end

  describe 'counters' do
    it 'writes counter() in a ::before, after a counter-set' do
      s = page('<div class=c><h2><span id=a>a</span></h2><h2><span id=b>b</span></h2><h2 style="counter-set:sec 7"><span id=c>c</span></h2><h2><span id=d>d</span></h2></div>',
               '.c { counter-reset: sec } .c h2 { font: inherit; margin: 0; counter-increment: sec } .c h2::before { content: counter(sec) ". " }')
      {'a' => '1. ', 'b' => '2. ', 'c' => '7. ', 'd' => '8. '}.each do |id, text|
        expect(x_of(s, id)).to be_within(0.01).of(text_width(s, text)), id
      end
    end

    it 'writes counters() through nested scopes' do
      s = page('<div class=n><ol><li><span id=a>x</span><ol><li><span id=b>y</span><li><span id=c>z</span><ol><li><span id=d>w</span></ol></ol><li><span id=e>v</span></ol></div>',
               '.n ol { counter-reset: item; list-style: none } .n li::before { content: counters(item, ".") " "; counter-increment: item }')
      {'a' => [40, '1 '], 'b' => [80, '1.1 '], 'c' => [80, '1.2 '], 'd' => [120, '1.2.1 '], 'e' => [40, '2 ']}.each do |id, (left, text)|
        expect(x_of(s, id)).to be_within(0.01).of(left + text_width(s, text)), id
      end
    end

    it 'writes a counter in another style, and one never made as 0' do
      s = page('<div style="counter-reset:a 5"><span style="counter-increment:a 2"></span><span id=t></span></div>',
               '#t::before { content: counter(a) "-" counter(a, lower-alpha) "-" counter(zz) }')
      expect(width_of(s, 't')).to be_within(0.01).of(text_width(s, '7-g-0'))
    end

    # CSS Contain 2 §3.4: an increment under style containment — `contain: style`, a size container type — "create[s] a
    # new counter" of the contained box's own, which goes no further (`container-type-containment.html`: 5, not 2005).
    # It starts at 0, as any counter an increment makes: Firefox 1000 inside; Chrome starts it at the outer value, 1005.
    it 'keeps the increments under style containment in their subtree' do
      s = page(<<~HTML, '#t::before, #u::before { content: counter(foo) }')
        <div style="counter-set: foo 5">
          <section style="contain: style"><span style="counter-increment: foo 1000"><span id=u></span></span></section>
          <section style="container-type: inline-size"><span style="counter-increment: foo 1000"></span></section>
          <span id=t></span>
        </div>
      HTML
      expect(width_of(s, 't')).to be_within(0.01).of(text_width(s, '5'))
      expect(width_of(s, 'u')).to be_within(0.01).of(text_width(s, '1000'))
    end

    # An `<object>` that renders its fallback content is no replaced element: its children are laid out, and counted.
    it 'counts the items of an object\'s fallback content' do
      s = page('<object><ol style="list-style-position:inside"><li><span id=a>a</span><li><span id=b>b</span></ol></object>')
      expect(x_of(s, 'a')).to be_within(0.01).of(40 + text_width(s, '1. '))
      expect(x_of(s, 'b')).to be_within(0.01).of(40 + text_width(s, '2. '))
    end

    it 'nests quotes by their depth' do
      s = page('<p style="margin:0"><q id=a>a<q>b<q>c</q></q></q></p>')
      expect(width_of(s, 'a')).to be_within(0.01).of(text_width(s, "\u201Ca\u2018b\u2018c\u2019\u2019\u201D"))
    end

    # A counter's value is the tree's, so an item put in front renumbers every one after it — whose own subtrees did not
    # change, and are put back from the last layout where nothing in them did (walk.rs `splice`).
    it 'renumbers the items after one put in front' do
      items = %w[a b c d e f g h i].map {|id| "<li><div style=\"display:inline\"><span id=#{id}>#{id}</span></div>" }.join
      s = page(%(<ol id=o style="list-style-position:inside">#{items}</ol>))
      expect(x_of(s, 'i')).to be_within(0.01).of(40 + text_width(s, '9. '))
      s.execute_script("document.getElementById('o').prepend(document.createElement('li'))")
      expect(x_of(s, 'i')).to be_within(0.01).of(40 + text_width(s, '10. '))
      expect(x_of(s, 'a')).to be_within(0.01).of(40 + text_width(s, '2. '))
      s.execute_script("document.getElementById('o').firstChild.remove()")
      expect(x_of(s, 'i')).to be_within(0.01).of(40 + text_width(s, '9. '))
    end
  end

  describe 'in a screenshot' do
    def shot(s)
      path = File.join(Dir.tmpdir, "csim-marker-#{Process.pid}-#{rand(1 << 32)}.png")
      s.driver.save_screenshot(path)
      img = Raster.read(path)
      yield ->(x, y) { img[x, y].first(3) }
    ensure
      File.delete(path) if path && File.exist?(path)
    end

    def red?(px) = px[0] > 200 && px[1] < 80 && px[2] < 80

    # Chrome and Firefox (16px monospace, `padding-left: 100px`): every marker's `1.` ends at x 100, the item's content
    # edge — beside a text-indented line, a centred and a right-aligned one, a block child's line, a padded block child's
    # and a flex item's — each on its line's baseline.
    it 'paints an outside marker against the content edge, on the first baseline' do
      s = page(<<~HTML, 'ol { padding-left: 100px } li { width: 200px; line-height: 22px } ::marker { color: rgb(255, 0, 0) }')
        <ol><li>aa</li></ol>
        <ol><li style="text-indent:30px">aa</li></ol>
        <ol><li style="text-align:right">aa</li></ol>
        <ol><li><div style="margin-top:10px;padding-left:20px">bb</div></li></ol>
        <ol><li><div style="display:flex">cc</div></li></ol>
      HTML
      shot(s) do |at|
        [0, 22, 44, 76, 98].each do |top|
          row = (top + 4..top + 18).to_a
          ink = (60..110).select {|x| row.any? {|y| red?(at.call(x, y)) } }
          expect(ink).not_to be_empty, "no marker on the line at #{top}"
          expect(ink.max).to be_between(85, 99), "the marker on the line at #{top} ends at #{ink.max}"
          expect(ink.min).to be >= (100 - (3 * 9.6)).floor # `1. `, its space unpainted
        end
      end
    end

    it 'paints a disc and an inside number' do
      s = page('<ul><li>aa</li></ul><ol style="list-style-position:inside"><li>bb</li></ol>', '::marker { color: rgb(255, 0, 0) }')
      shot(s) do |at|
        expect((20..40).any? {|x| (4..18).any? {|y| red?(at.call(x, y)) } }).to be(true)
        expect((40..60).any? {|x| (22..40).any? {|y| red?(at.call(x, y)) } }).to be(true)
        expect((0..39).none? {|x| (22..40).any? {|y| red?(at.call(x, y)) } }).to be(true)
      end
    end
  end
end
