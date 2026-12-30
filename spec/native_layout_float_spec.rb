# frozen_string_literal: true
# Native layout — floats (§9.5), held to recorded goldens. A float is placed in the band its own parent's
# content box leaves (left/right, dropping when it doesn't fit), sized from its own content where its width
# is `auto` (§10.3.5), and CONTAINED by the auto height of the box that establishes the context — which is
# the nearest ancestor that does, however many plain blocks lie between: native shifts the rectangle up
# through each of them.
require 'capybara/simulated'
require 'rack'
require_relative 'support/session_teardown'
require_relative 'support/chrome_figures'
require_relative 'support/layout_golden'

RSpec.describe 'native layout float' do
  def page(body)
    html = %(<!doctype html><html><head><meta charset="utf-8"></head><body style="margin:0">#{body}</body></html>)
    Rack::Builder.new { run ->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] } }.to_app
  end

  def expect_layout(body) = expect_layout_golden(body)

  it 'matches a BFC owner containing a left float (clearfix)' do
    expect_layout('<div style="overflow:hidden"><div style="float:left;width:80px;height:120px"></div></div>')
  end

  it 'matches a right float against the right edge' do
    expect_layout('<div style="overflow:hidden;width:300px"><div style="float:right;width:80px;height:50px"></div></div>')
  end

  it 'matches two left floats where the second drops below the first' do
    expect_layout(<<~HTML)
      <div style="overflow:hidden;width:200px">
        <div style="float:left;width:120px;height:40px"></div>
        <div style="float:left;width:120px;height:30px"></div>
      </div>
    HTML
  end

  it 'matches a left + right float pair sitting side by side' do
    expect_layout(<<~HTML)
      <div style="overflow:hidden;width:300px">
        <div style="float:left;width:80px;height:60px"></div>
        <div style="float:right;width:80px;height:40px"></div>
      </div>
    HTML
  end

  it 'matches an in-flow block BEFORE a float (float sits below it)' do
    expect_layout(<<~HTML)
      <div style="overflow:hidden;width:300px">
        <div style="height:20px"></div>
        <div style="float:left;width:80px;height:60px"></div>
      </div>
    HTML
  end

  it 'matches text (in a sibling block) wrapping around a left float' do
    expect_layout(<<~HTML)
      <div style="overflow:hidden;width:400px">
        <div style="float:left;width:120px;height:60px"></div>
        <div>The quick brown fox jumps over the lazy dog and then keeps on running well past the float and onto full width lines below it right here.</div>
      </div>
    HTML
  end

  it 'matches text wrapping around a right float' do
    expect_layout(<<~HTML)
      <div style="overflow:hidden;width:400px">
        <div style="float:right;width:120px;height:60px"></div>
        <div>The quick brown fox jumps over the lazy dog and then keeps on running well past the float and onto full width lines below it right here.</div>
      </div>
    HTML
  end

  # The media object (§9.5): a sibling that ESTABLISHES its own BFC (overflow / flow-root) does not overlap the
  # float — its whole border box sits in the band the float leaves, narrowed to it, so the two read as columns.
  it 'matches a BFC sibling shrinking into the band beside a left float' do
    expect_layout('<div style="display:flow-root;width:300px"><div style="float:left;width:80px;height:40px"></div><div style="overflow:hidden;height:30px">x</div></div>')
  end

  it 'matches a BFC sibling beside a right float, and under rtl' do
    expect_layout('<div style="display:flow-root;width:300px"><div style="float:right;width:80px;height:40px"></div><div style="overflow:hidden;height:30px">x</div></div>')
    expect_layout('<div dir="rtl" style="display:flow-root;width:300px"><div style="float:right;width:80px;height:40px"></div><div style="overflow:hidden;height:30px">x</div></div>')
  end

  it 'matches a declared-width BFC sibling that keeps its size in the band' do
    expect_layout('<div style="display:flow-root;width:300px"><div style="float:left;width:80px;height:40px"></div><div style="overflow:hidden;width:100px;height:30px"></div></div>')
  end

  it 'matches a BFC sibling too wide for the band dropping below the float' do
    expect_layout('<div style="display:flow-root;width:300px"><div style="float:left;width:80px;height:40px"></div><div style="overflow:hidden;width:280px;height:30px"></div></div>')
  end

  it 'matches a flow-root TEXT sibling avoiding the float with its box (not routing its lines)' do
    expect_layout('<div style="display:flow-root;width:300px"><div style="float:left;width:80px;height:40px"></div><div style="display:flow-root;width:100px;height:30px">x</div></div>')
  end

  it 'matches a line dropping below a wide float its first word cannot clear' do
    expect_layout(<<~HTML)
      <div style="overflow:hidden;width:400px">
        <div style="float:left;width:360px;height:50px"></div>
        <div>Supercalifragilisticexpialidocious wordsmith wander</div>
      </div>
    HTML
  end

  it 'matches a shorter float where lower lines regain full width' do
    expect_layout(<<~HTML)
      <div style="overflow:hidden;width:300px">
        <div style="float:left;width:100px;height:20px"></div>
        <div>alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma tau</div>
      </div>
    HTML
  end

  it 'matches a clear:left block dropping below a left float' do
    expect_layout(<<~HTML)
      <div style="overflow:hidden;width:300px">
        <div style="float:left;width:100px;height:60px"></div>
        <div style="clear:left;height:20px"></div>
      </div>
    HTML
  end

  it 'matches clear:both below a left + right float pair' do
    expect_layout(<<~HTML)
      <div style="overflow:hidden;width:300px">
        <div style="float:left;width:80px;height:60px"></div>
        <div style="float:right;width:80px;height:40px"></div>
        <div style="clear:both;height:20px"></div>
      </div>
    HTML
  end

  it 'matches a cleared text block laying out full width below the float' do
    expect_layout(<<~HTML)
      <div style="overflow:hidden;width:300px">
        <div style="float:left;width:100px;height:60px"></div>
        <div style="clear:left">now on full width lines below the float because it was cleared here</div>
      </div>
    HTML
  end

  it 'matches a cleared block whose descendant margin collapses through its open top' do
    # The inner p's margin-top collapses through the cleared div's open top edge, so the div's collapsing
    # top margin is 60 (not its own 0) — it must sit at 60 (past the 30px float), not at 30.
    expect_layout(<<~HTML)
      <div style="overflow:hidden;width:300px">
        <div style="float:left;width:80px;height:30px"></div>
        <div style="clear:left"><p style="margin-top:60px;height:20px"></p></div>
      </div>
    HTML
  end

  # The everyday clearfix — an empty `clear: both` box, which COLLAPSES THROUGH — moves the flow itself to the
  # clearance line (§8.3.1), so the block around a row of floats and one is as tall as the floats and the next row
  # starts below it: Chrome puts the third of three such rows at 40 in a 60px column — not all three at 0, collapsed
  # through — and keeps the margin after the clearfix (the `<p>` at 66, not 50).
  it 'places a clearfix at the clearance line and the row around it below the one before' do
    row = '<div><div style="float:left;width:200px;height:20px"></div><div style="clear:both"></div></div>'
    {
      %(<div style="width:600px">#{row}#{row}#{row.sub('<div>', '<div id="m">')}</div>)                                                                             => [0, 40, 600, 20],
      '<div style="width:200px"><div style="float:left;width:50px;height:50px"></div><div style="clear:both"></div><p id="m" style="margin:16px 0">after</p></div>' => [0, 66, 200, 18],
      # …and the line after it takes the band there, past the float (not the band beside it: x 50)
      '<div style="width:200px;position:relative"><div><div style="float:left;width:50px;height:50px"></div><div style="clear:both"></div>' \
      '<span id="m" style="position:absolute;width:5px;height:5px"></span></div></div>'                                                                             => [0, 50, 5, 5]
    }.each do |body, rect|
      expect_layout(body)
      expect(laid_out_rect(body)).to eq(rect)
    end
    # …which it takes after a box collapsing through that held a FLOAT too — the band beside the float it placed,
    # where a block-level out-of-flow box is at the content edge whatever the floats.
    {'span' => 50, 'div' => 0}.each do |tag, x|
      body = '<div style="width:200px;position:relative"><div><div><div style="float:left;width:50px;height:50px"></div></div>' \
             "<#{tag} id=\"m\" style=\"position:absolute;width:5px;height:5px\"></#{tag}></div></div>"
      expect_layout(body)
      expect(laid_out_rect(body)[0]).to eq(x), body
    end
  end

  # …and where the clearfix has MARGINS of its own, or a margin is still open above it, the clearance absorbs them: the box
  # stands AT the float bottom, and the flow goes on from there less its top margin.
  it 'counts the margins of a clearfix from above the clearance line' do
    {
      '<div style="width:200px"><div style="float:left;width:50px;height:50px"></div><div style="clear:both;margin-top:12px"></div><div id="m">x</div></div>'                      => 50,
      '<div style="width:200px"><p style="margin:0 0 15px">pp</p><div style="float:left;width:40px;height:30px"></div><div id="m" style="clear:both"></div><div>x</div></div>'     => 63,
      '<div style="width:200px"><div style="float:left;width:50px;height:50px"></div><div style="clear:both;margin:10px 0 25px"></div><p id="m" style="margin:16px 0">p</p></div>' => 65,
      '<div style="width:300px;overflow:hidden"><div style="float:left;width:100px;height:60px"></div><div id="m" style="clear:left;margin:20px 0"></div></div>'                   => 60
    }.each do |body, y|
      expect_layout(body)
      expect(laid_out_rect(body)[1]).to eq(y), body
    end
  end

  # An empty box whose `clear` finds its floats all above it has no clearance: its margins are its neighbours' and its
  # parent's, as any other's — a clearfix, `::after` or box, in a block with margins well past a float. Chrome's figures,
  # and Firefox's.
  it 'collapses the margins of a clearfix past its floats' do
    above = ->(gap) { %(<div style="float:left;width:50px;height:50px"></div><div style="height:#{gap}px"></div>) }
    style = '<style>.c::after { content: ""; display: block; clear: both }</style>'
    after = '<div id="m" style="height:10px"></div>'
    {
      "#{above.(60)}<div style=\"margin:10px 0 20px\"><div style=\"clear:both\"></div></div>#{after}"                             => 80,
      "#{style}#{above.(60)}<div class=\"c\" style=\"margin:20px 0\"></div>#{after}"                                              => 80,
      "#{style}#{above.(40)}<div class=\"c\" style=\"margin:20px 0\"></div>#{after}"                                              => 60,
      "#{style}#{above.(10)}<div class=\"c\" style=\"margin:20px 0\"></div>#{after}"                                              => 70,
      "#{style}#{above.(60)}<div class=\"c\" style=\"margin:20px 0\"><div class=\"c\" style=\"margin:30px 0\"></div></div>#{after}" => 90
    }.each do |body, y|
      expect_layout(body)
      expect([body, laid_out_rect(body)[1]]).to eq([body, y])
    end
  end

  # A float its negative bottom margin takes above its own top is cleared from that top. Chrome's figure, and Firefox's.
  it 'clears a float with less than no height where it is' do
    body = '<div style="height:20px"></div><div style="float:left;width:50px;height:10px;margin-bottom:-20px"></div>' \
           '<div id="m" style="clear:left;margin-top:-15px;height:5px"></div>'
    expect_layout(body)
    expect(laid_out_rect(body)[1]).to eq(20)
  end

  # Whether a first box has clearance is asked of all its margin collapses with, a box that clears a float among them included
  # (CSS 2 §9.5.2): 30 - 8 here, which is short of the 25px float, where 30 would not be. Chrome's figures, and Firefox's.
  it 'asks a first empty box where the ones after it that clear would leave it' do
    boxes = ->(margin) {
      body = '<div style="height:20px"></div><div style="float:left;width:50px;height:25px"></div><div id="m"><div style="clear:both"></div>' \
             '<div style="margin-top:30px"><div style="float:left;width:20px;height:5px"></div></div>' \
             "<div style=\"clear:both;margin-bottom:#{margin}px\"></div></div>"
      laid_out_rect(body).values_at(1, 3)
    }
    expect(boxes.(-8)).to eq([20, 52])
    expect(boxes.(-25)).to eq([20, 35])
  end

  # …and of the margin of a box after the one that holds it: 30 - 25, short of the 10px float on the right.
  it 'asks a first box where the box after its parent would leave it' do
    body = '<div style="height:20px"></div><div style="float:right;width:50px;height:10px"></div><div id="m"><div><div style="margin-bottom:30px">' \
           '<div style="clear:right"><div style="float:left"></div></div></div><div style="clear:both"></div></div><div style="margin-top:-25px;height:20px"></div></div>'
    expect(laid_out_rect(body).values_at(1, 3)).to eq([20, 35])
  end

  # …nor by the float in the box it ends alone: a clearfix goes below the one before that box too, however large the margin
  # after it that this one's would join.
  it 'clears a float before the box it is the first in, and one in it' do
    body = '<div style="float:left;width:50px;height:50px"></div>head<div><div><div style="float:left;width:30px;height:20px"></div>' \
           '<div id="m" style="clear:both"></div></div><p style="margin:40px 0 0">p</p></div>'
    expect(laid_out_rect(body)[1]).to eq(50)
  end

  # An empty inline box on a line that comes to hold nothing goes past a float at the top of that line, and past none further
  # down. Chrome's figures, and Firefox's.
  it 'leaves an empty inline box where it is beside a float below its line' do
    float = ->(margin) { %(<span id="m"><div style="float:left;width:90px;height:20px;margin:#{margin}"></div></span>) }
    below = '<div style="margin-bottom:-4px"><div style="height:5px"></div><div style="float:right;width:9px;height:3px"></div></div>'
    {
      "<div style=\"height:5px\"></div>#{float.('0')}" => 90,
      "#{below}#{float.('0')}"                         => 0,
      "#{below}#{float.('-6px 0 -70px')}"              => 0
    }.each {|body, x| expect([body, laid_out_rect(body)[0]]).to eq([body, x]) }
  end

  # …where such a float, no higher than the one before it, has its bottom margin take its margin box above its own top, it
  # narrows no line, though it is there to be cleared. Chrome's figures, and Firefox's.
  it 'goes round no float of a negative height' do
    below = '<div style="margin-bottom:-4px"><div style="height:5px"></div><div style="float:right;width:9px;height:3px"></div></div>'
    float = ->(side) { %(<b style="float:#{side};width:20px;height:20px;margin:0 0 -70px"></b>) }
    {
      "#{below}<div style=\"width:100px\"><span id=\"m\">tt </span>#{float.('left')}x</div>"                 => 0,
      "#{below}<div style=\"width:100px;text-align:right\"><span id=\"m\"></span>#{float.('right')}</div>" => 100
    }.each {|body, x| expect([body, laid_out_rect(body)[0]]).to eq([body, x]) }
  end

  # `contain` and multicol establish a formatting context of their own (css-contain-2 §2.1, css-multicol-1 §2):
  # they hold their children's margins in AND own the floats inside them, both halves natively.
  it 'keeps a contain/multicol formatting context natively' do
    expect_layout('<div style="contain:layout"><p style="margin-top:30px">hi there</p></div>')
    expect_layout('<div style="column-count:2"><p style="margin-top:30px">hi there</p></div>')
    expect_layout('<div><p style="margin-top:30px">hi there</p></div>')
    expect_layout('<div style="width:300px"><div style="contain:layout"><div style="float:left;width:9px;height:4px"></div></div></div>')
  end

  # A PARTIAL clear — a float left on the side the box does not name still reaches the line it lands on — is a block
  # beside that float like any other: its box keeps the full width and the lines inside it route round the float, read
  # in its own frame at the clearance line — and one that starts its own context AVOIDS the float, placed in the band
  # it leaves from the clearance line down, as the flow places one. Chrome's figures: the text beside a right float is
  # 44 tall, below a 20px left float beside a 60px right one it starts at 20; a flow-root beside the right float
  # narrows to 150, and a 100px one beside a 150px float drops below it to 50.
  it 'lays out a partial clear beside the float it leaves, or avoiding it where the box starts a context' do
    {
      '<div style="width:200px;font:16px monospace"><div style="float:right;width:50px;height:50px"></div><div id="m" style="clear:left">aa bb cc dd ee ff gg hh</div></div>' => [0, 44],
      '<div style="width:200px;font:16px monospace"><div style="float:left;width:40px;height:20px"></div><div style="float:right;width:50px;height:60px"></div>' \
      '<div id="m" style="clear:left">aa bb cc dd ee ff gg hh</div></div>'                                                                                                => [20, 44]
    }.each do |body, (y, h)|
      expect_layout(body)
      session = simulated_session(page(body)); session.visit '/'
      expect(session.evaluate_script("(r => [r.y, r.height])(document.getElementById('m').getBoundingClientRect())")).to eq([y, h])
    end
    expect_layout('<div style="overflow:hidden;width:300px"><div style="float:right;width:80px;height:60px"></div><div style="clear:left;height:20px"></div></div>')
    expect_layout('<div style="overflow:hidden;width:300px"><div style="float:right;width:80px;height:60px"></div><div style="clear:right;height:20px"></div></div>')
    {
      '<div style="width:200px;font:16px monospace"><div style="float:right;width:50px;height:50px"></div><div id="m" style="clear:left;display:flow-root">aa bb cc dd ee ff gg hh</div></div>' => [0, 0, 150],
      '<div style="width:200px;font:16px monospace"><div style="float:right;width:150px;height:50px"></div><div id="m" style="clear:left;display:flow-root;width:100px">x</div></div>'     => [0, 50, 100]
    }.each do |body, rect|
      expect_layout(body)
      session = simulated_session(page(body)); session.visit '/'
      expect(session.evaluate_script("(r => [r.x, r.y, r.width])(document.getElementById('m').getBoundingClientRect())")).to eq(rect)
    end
  end

  # …and a FULL clear is laid out against the context too, not an empty one: a descendant pulled back above the
  # clearance line by a negative margin meets the floats there, and a nested `clear` clears them (native gave the
  # block 34 where Chrome says 42 — the review of e69b6e66). A box that starts its own context and has to DROP
  # below a float it is too wide for drops by its used height, not a zero auto one (y 70, Chrome too; not squeezed
  # into a 1px gap at 20), and a `display: table` beside or between floats is placed by its USED width, which the
  # table algorithm may grow past the declared one (x 110 for `margin-left: auto`, 55 inside `<center>`, and a
  # 70px-wide one dropping below a 140px float to y 20 — not all three placed by the declared 60).
  it 'lays a cleared box out against the floats, and places a context-starting box by its used size' do
    {
      '<div style="width:200px;font:16px monospace"><div style="float:left;width:40px;height:20px"></div><div style="clear:left;padding-top:2px;"><div id="m" style="clear:left;margin-top:-10px;">nested</div></div></div>' => [0, 20],
      '<div style="width:200px;font:16px monospace"><div style="float:left;width:150px;height:20px"></div><div style="height:50px"></div><div style="float:left;width:150px;height:20px"></div>' \
      '<div id="m" style="display:flow-root;width:100px;margin-top:-40px"><div style="height:50px"></div></div></div>'                                                                                   => [0, 70],
      '<div style="width:200px;font:16px monospace"><div id="m" style="display:table;width:60px;margin-left:auto"><div style="width:90px;height:10px"></div></div></div>'                                 => [110, 0],
      '<div style="width:200px;font:16px monospace"><center><div id="m" style="display:table;width:60px"><div style="width:90px;height:10px"></div></div></center></div>'                                => [55, 0],
      '<div style="width:200px;font:16px monospace"><div style="float:left;width:140px;height:20px"></div><div id="m" style="display:table;width:60px"><div style="width:70px;height:10px"></div></div></div>' => [0, 20]
    }.each do |body, xy|
      expect_layout(body)
      session = simulated_session(page(body)); session.visit '/'
      expect(session.evaluate_script("(r => [r.x, r.y])(document.getElementById('m').getBoundingClientRect())")).to eq(xy)
    end
  end

  # A float's CONTAINING BLOCK is its own parent; the CONTEXT it is recorded in is the nearest ancestor that
  # establishes one, however many plain blocks lie between (§9.5). Native lays the float out in its parent's
  # frame and shifts the rectangle up through each of them, so the everyday `.row > .col { float: left }` —
  # the single biggest decline class in the shape corpus, 123 of 360 — lays out natively.
  it 'threads a float up through the plain blocks between it and the context that owns it' do
    expect_layout('<div style="width:300px;overflow:hidden"><div><div style="float:left;width:100px;height:30px"></div>' \
                  '<div style="float:left;width:100px;height:40px"></div></div></div>')
    expect_layout('<div style="width:300px;overflow:hidden"><div><div style="float:left;width:50px;height:20px"></div></div>' \
                  '<div>hello there world</div></div>')
    expect_layout('<div style="width:300px;overflow:hidden"><div><div style="float:left;width:50px;height:50px"></div></div>' \
                  '<div style="clear:left;height:5px"></div></div>')
    # …and the float is placed in ITS OWN parent's content box, not the owner's: a narrower wrapper holds it in.
    expect_layout('<div style="width:300px;overflow:hidden"><div style="margin-left:40px;width:200px">' \
                  '<div style="float:right;width:50px;height:50px"></div></div>' \
                  '<div style="clear:right;height:5px"></div></div>')
  end

  # Every hop the rectangle is shifted by: a wrapper's padding and border (the float sits at its CONTENT
  # origin), its margin and whatever the flow above it came to (the wrapper's own y), and two wrappers rather
  # than one. The owner contains the lot, which is what its height says.
  it 'shifts the escaped rectangle by every frame between the float and the owner' do
    expect_layout('<div style="width:300px;overflow:hidden"><div style="padding-left:10px"><div style="padding-left:20px">' \
                  '<div style="float:left;width:50px;height:50px"></div></div></div></div>')
    expect_layout('<div style="width:300px;overflow:hidden"><div style="padding:10px 20px"><div style="float:left;width:50px;height:50px"></div></div></div>')
    expect_layout('<div style="width:300px;overflow:hidden"><div style="border:5px solid"><div style="float:left;width:50px;height:50px"></div></div></div>')
    expect_layout('<div style="width:300px;overflow:hidden"><div style="margin:20px 0"><div style="float:left;width:50px;height:50px"></div></div></div>')
    expect_layout('<div style="width:300px;overflow:hidden"><div style="height:10px"></div><div><div style="float:left;width:50px;height:50px"></div></div></div>')
    expect_layout('<div style="width:300px;overflow:hidden"><div>text before<div style="height:5px"></div></div><div><div style="float:left;width:50px;height:50px"></div></div></div>')
    # …an rtl owner puts a NARROWER wrapper at its right content edge, so the hop is 200 wide (a full-width
    # wrapper would sit at 0 in either direction and prove nothing).
    expect_layout('<div style="width:300px;overflow:hidden;direction:rtl"><div style="width:100px">' \
                  '<div style="float:left;width:50px;height:50px"></div></div></div>')
  end

  # A CLEARED child is measured before it is placed (its clearance needs its own collapsed top margin), in a
  # context of its own — and what it leaves there has to be shifted in like any other child's. Dropped, a
  # float inside a cleared box vanished from the context: the next `clear` sibling cleared past nothing and
  # the owner's height stopped short (native 115 where Chrome says 155).
  it 'keeps the floats that escape a cleared child' do
    expect_layout('<div style="width:300px;overflow:hidden"><div style="float:left;width:100px;height:100px"></div>' \
                  '<div style="clear:left;height:10px"><div style="float:left;width:50px;height:50px"></div></div>' \
                  '<div style="clear:left;height:5px"></div></div>')
    expect_layout('<div style="width:300px;overflow:hidden"><div style="float:left;width:100px;height:100px"></div>' \
                  '<div style="clear:left;padding-top:10px"><div style="float:left;width:50px;height:50px"></div></div>' \
                  '<div style="clear:left;height:5px"></div></div>')
    expect_layout('<div style="width:300px;overflow:hidden"><div style="float:right;width:100px;height:100px"></div>' \
                  '<div style="clear:right;height:10px"><div style="float:right;width:50px;height:50px"></div></div>' \
                  '<div style="clear:right;height:5px"></div></div>')
  end

  # A cleared FIRST child under an open top edge: §8.3.1 excludes a box with clearance from collapsing into
  # its parent, and the clearance line REPLACES its top margin rather than adding to it. Both halves were
  # wrong the moment the walk let a float sit beside a plain wrapper (this arm had been dead code): the margin
  # moved the wrapper AND positioned the child, so a `clear: left; margin-top: 20px` first child after a 5px
  # float landed at 25 where Chrome puts it at 5.
  it 'gives a cleared first child the clearance line, not its collapsed margin' do
    %w[60px 5px].each do |h|
      expect_layout(%(<div style="width:300px;overflow:hidden"><div><div style="float:left;width:100px;height:#{h}"></div>) +
                    '<div style="clear:left;margin-top:20px;height:10px"></div></div></div>')
    end
    expect_layout('<div style="width:300px;overflow:hidden"><div><div style="float:left;width:100px;height:60px"></div>' \
                  '<div style="clear:left;margin-top:-20px;height:10px"></div></div></div>')
    # …the margin it folds through from its own first descendant goes the same way
    expect_layout('<div style="width:300px;overflow:hidden"><div><div style="float:left;width:100px;height:60px"></div>' \
                  '<div style="clear:left"><div style="margin-top:20px;height:10px"></div></div></div></div>')
    # …a float lifted ABOVE the wrapper's content top clears to nothing, so the box stays at the top
    expect_layout('<div style="width:300px;overflow:hidden"><div><div style="float:left;margin-top:-40px;width:100px;height:20px"></div>' \
                  '<div style="clear:left;margin-top:20px;height:10px"></div></div></div>')
    # …and with the float inside it, the cleared child both takes its clearance and hands the float on
    expect_layout('<div style="width:300px;overflow:hidden"><div><div style="float:left;width:100px;height:60px"></div>' \
                  '<div style="clear:left;margin-top:20px;height:10px"><div style="float:left;width:50px;height:50px"></div></div>' \
                  '<div style="clear:left;height:5px"></div></div></div>')
  end

  # §9.4.3 is a PAINT-time shift: it changes no other box's layout, so the rectangle the enclosing formatting
  # context excludes at is the float's UNSHIFTED one even though the float is painted at the shift. Native
  # applies the offset after the flow (rec[39..40]); a relative block's subtree laid out at the shifted origin
  # would record a rectangle carrying the ancestor's offset, and put the `clear` box below at 60 where Chrome
  # says 50.
  it 'excludes a float at its unshifted rectangle under a relative ancestor' do
    shell = '<div style="width:300px;overflow:hidden">'
    float = '<div style="float:left;width:50px;height:50px"></div>'
    clear = '<div style="clear:left;height:5px"></div>'
    ['position:relative;top:10px', 'position:relative;left:20px', 'position:relative;top:-8px',
     'position:relative'].each do |shift|
      expect_layout(%(#{shell}<div style="#{shift}">#{float}</div>#{clear}</div>))
      # …however many plain blocks lie between the shift and the float, and nested shifts too
      expect_layout(%(#{shell}<div style="#{shift}"><div>#{float}</div></div>#{clear}</div>))
      expect_layout(%(#{shell}<div style="#{shift}"><div style="position:relative;top:5px">#{float}</div></div>#{clear}</div>))
    end
    # …and a shift on the box that OWNS the context, which moves with its own floats and never diverged
    expect_layout(%(<div style="width:300px;overflow:hidden;position:relative;top:10px"><div>#{float}</div>#{clear}</div>))
  end

  # §10.3.5: a float's AUTO width SHRINKS TO FIT where a block's fills — its min-content widened to the room
  # its containing block leaves it, capped at its max-content. Native measures that from the float's own
  # content like every other content-sized box.
  it 'shrinks an auto-width float to fit its own content' do
    expect_layout('<div style="width:300px;overflow:hidden"><div style="float:left">hi there</div></div>')
    # …capped at the room, so a long run wraps inside the float rather than overflowing it
    expect_layout('<div style="width:300px;overflow:hidden"><div style="float:left">one two three four five ' \
                  'six seven eight nine ten eleven twelve</div></div>')
    # …its own edges ride the width — a PERCENTAGE one is the interesting half, since an intrinsic
    # contribution resolves it against nothing and the used width has to put it back (`pctEdgesX`).
    expect_layout('<div style="width:300px;overflow:hidden"><div style="float:left;padding:0 10px;border:2px solid">hi</div></div>')
    expect_layout('<div style="width:400px;overflow:hidden"><div style="float:left;padding:0 10%">hello there</div></div>')
    expect_layout('<div style="width:400px;overflow:hidden"><div style="float:left;margin:0 5%;padding:0 10%">hello there</div></div>')
    expect_layout('<div style="width:300px;overflow:hidden"><div style="float:right;margin:0 20px">hi there</div></div>')
    # …and its own min/max clamp the result, as they do a declared width — where `box-sizing` finally shows,
    # because the border-box floor is applied AFTER the clamp (a `max-width: 5px` border box is its own 20px
    # of padding wide, a content box 25).
    expect_layout('<div style="width:300px;overflow:hidden"><div style="float:left;max-width:30px">hi there</div></div>')
    expect_layout('<div style="width:300px;overflow:hidden"><div style="float:left;min-width:200px">hi</div></div>')
    expect_layout('<div style="width:300px;overflow:hidden"><div style="float:left;box-sizing:border-box;padding:0 10px;max-width:5px">hi</div></div>')
    expect_layout('<div style="width:300px;overflow:hidden"><div style="float:left;padding:0 10px;max-width:5px">hi</div></div>')
    # …an intrinsic-size KEYWORD on a float is the same helper's other arm, not the fit-content one
    %w[min-content max-content fit-content].each do |kw|
      expect_layout(%(<div style="width:300px;overflow:hidden"><div style="float:left;width:#{kw}">bb cc</div></div>))
    end
    # …a box child, not text, sizes it just the same, and the flow around it still clears
    expect_layout('<div style="width:300px;overflow:hidden"><div style="float:left"><div style="width:40px;height:10px"></div></div>' \
                  '<div style="clear:left;height:5px"></div></div>')
    expect_layout('<div style="width:300px;overflow:hidden"><div style="float:left">hi</div><div>text beside the float</div></div>')
  end

  # A RELATIVELY SHIFTED float declined until 2026-09-20 on the argument that it "carries an offset native
  # would have to apply" — which it does, through `rec[39..40]`, exactly as every other box's does. What makes
  # that the right answer for a float is §9.4.3: the shift is a PAINT-time one, so the box moves and the
  # RECTANGLE this context excludes at does not. Both halves are asserted, because the box alone would pass on
  # an engine that moved the band with it.
  # Each shape needs a VERTICAL component on the float's own offset for the band half to be observable at
  # all — an `overflow:hidden` owner takes its height from `floats_bottom`, so a band that moved with the box
  # changes it. A horizontal-only shift would move line content alone.
  it 'moves a relative float\'s box and leaves its band where the flow put it' do
    expect_layout('<div style="width:300px;overflow:hidden"><div style="float:left;position:relative;left:12px;top:-7px;width:50px;height:50px"></div><div>text beside it</div><div style="clear:left;height:5px"></div></div>')
    # (a PERCENTAGE offset needs a definite height to resolve against — against an auto one it is 0, and the
    # shape then tests nothing at all, which is how it first shipped here.)
    expect_layout('<div style="width:300px;height:120px;overflow:hidden"><div style="float:right;position:relative;top:25%;width:50px;height:50px"></div><div>text</div><div style="clear:both;height:5px"></div></div>')
    # …and its own shift composes with an ancestor's, each through its own record
    expect_layout('<div style="width:300px;overflow:hidden"><div style="position:relative;top:10px;left:20px"><div style="float:left;position:relative;left:12px;top:9px;width:50px;height:50px"></div></div><div style="clear:left;height:5px"></div></div>')
  end

  # An ordinary BLOCK CONTAINER beside a float keeps its full width and OVERLAPS it (§9.5) — it is the LINES
  # inside it that route around the float, at whatever depth they sit. Native lays it out in this block's
  # context read in the child's own frame, which needs the child's origin, which needs its collapsed top
  # margin: so a child of a block whose context holds a float is measured once in an empty context for the
  # margin and again in the translated one. A first child under an open top edge sits at the content top
  # whatever its margin comes to, so it needs no such probe — and neither does any child of a block with no
  # float in its context, which is every block on a float-free page.
  it 'overlaps a plain block container with the float and routes the lines inside it' do
    expect_layout('<div style="width:300px;overflow:hidden"><div style="float:left;width:50px;height:50px"></div>' \
                  '<div style="height:20px"></div></div>')
    expect_layout('<div style="width:200px;overflow:hidden"><div style="float:left;width:100px;height:40px"></div>' \
                  '<div><div>one two three four five six seven eight nine</div></div></div>')
    # …and the band opens again below the float, mid-block
    expect_layout('<div style="width:200px;overflow:hidden"><div style="float:left;width:100px;height:20px"></div>' \
                  '<div><div>one two three four five six seven eight nine ten</div></div></div>')
    # …through two wrappers, a right float, and a wrapper whose own padding moves the frame
    expect_layout('<div style="width:200px;overflow:hidden"><div style="float:right;width:100px;height:40px"></div>' \
                  '<div><div><div>one two three four five six seven</div></div></div></div>')
    expect_layout('<div style="width:200px;overflow:hidden"><div style="float:left;width:100px;height:40px"></div>' \
                  '<div style="padding:5px 10px"><div>one two three four five six seven</div></div></div>')
    # …a BFC box nested inside the overlapping wrapper still avoids the float, in the wrapper's frame
    expect_layout('<div style="width:200px;overflow:hidden"><div style="float:left;width:100px;height:40px"></div>' \
                  '<div><div style="overflow:hidden;height:10px"></div></div></div>')
    # …and a second float-bearing wrapper places its float beside the first one's
    expect_layout('<div style="width:300px;overflow:hidden"><div><div style="float:left;width:50px;height:50px"></div></div>' \
                  '<div><div style="float:left;width:40px;height:20px"></div></div></div>')
    # …the sibling's own margin collapses through it as ever
    expect_layout('<div style="width:300px;overflow:hidden"><div style="float:left;width:50px;height:50px"></div>' \
                  '<div><div style="margin-top:30px;height:10px"></div></div></div>')
  end

  # …and a descendant PULLED ABOVE the block's own top by a negative margin meets floats the block's border
  # box never reaches, so which floats reach into a child is asked of the CONTEXT, not of the child's top: a
  # `margin-top:-40px` pull-up under a box that starts below the float laid its text out full width where
  # Chrome wraps it round.
  it 'routes a descendant pulled above its own block into the floats beside it' do
    expect_layout('<div style="width:200px;overflow:hidden"><div style="float:left;width:100px;height:40px"></div>' \
                  '<div style="height:51px"></div><div><div style="height:1px"></div>' \
                  '<div style="margin-top:-40px">one two three four five six seven eight</div></div></div>')
    # …the pull-up has to be a NON-FIRST descendant to test it: on the first child the negative margin folds
    # into the wrapper's own collapsed top, which the wrapper's position already carries.
    expect_layout('<div style="width:200px;overflow:hidden"><div style="float:left;width:100px;height:40px"></div>' \
                  '<div style="height:45px"></div><div><div style="height:1px"></div>' \
                  '<div><div style="margin-top:-30px">one two three four five six seven eight</div></div></div></div>')
  end

  # A box's margin must not DEPEND on the floats it is measured among, or the two measures the float paths
  # take disagree about where it goes: the translation was made at the first one's answer, and the second
  # one's is what places it. Whether a `clear` separates that margin from its parent's (§8.3.1) is therefore
  # answered STRUCTURALLY, off the record — a float earlier in the box's
  # formatting context, whether or not the measure that meets the box can see it. Derived from the floats in
  # hand instead, a cleared descendant contributed `{pos: 20, neg: -20}` to the float-free measure and
  # nothing to the float-aware one, which moved the box 10px.
  it 'keeps a cleared descendant\'s margin the same in both measures' do
    expect_layout('<div style="width:300px;overflow:hidden"><div style="float:left;width:100px;height:100px"></div>' \
                  '<div style="height:10px;margin-bottom:10px"></div>' \
                  '<div><div style="clear:left;margin-top:20px;height:5px"><div style="margin-top:-20px;height:1px"></div></div></div></div>')
    expect_layout('<div style="width:300px;overflow:hidden"><div style="float:left;width:100px;height:100px"></div>' \
                  '<div style="height:10px;margin-bottom:10px"></div>' \
                  '<div><div style="clear:left;margin-top:20px;height:5px"><div style="height:1px"></div></div></div></div>')
    # …and the same shape with nothing cleared inside it
    expect_layout('<div style="width:300px;overflow:hidden"><div style="float:left;width:100px;height:100px"></div>' \
                  '<div style="height:10px;margin-bottom:10px"></div>' \
                  '<div><div style="margin-top:20px;height:5px"><div style="margin-top:-20px;height:1px"></div></div></div></div>')
  end

  # A float ABOVE a block is placed all the same against what that block holds: a box that would CLEAR it takes
  # its margin and the clearance (65 tall, not 5), one that would AVOID it narrows, and an `overflow: hidden`
  # block beside a 100px float is the 200 the float leaves, not 300.
  it 'positions a block\'s content against a float above it' do
    above = '<div style="width:300px;overflow:hidden"><div style="float:left;width:100px;height:100px"></div>' \
            '<div style="height:40px"></div>'
    [
      '<div id="w"><div style="clear:left;margin-top:20px;height:5px"></div></div>',
      '<div id="w"><div style="overflow:hidden;height:25px"></div></div>',
      '<div id="w" style="overflow:hidden"><div style="height:25px"></div></div>',
      '<div id="w"><div style="margin-top:20px;height:5px"></div></div>'
    ].each {|inner| expect_layout("#{above}#{inner}</div>") }

    # …and a block that holds the float ITSELF
    expect_layout('<div style="width:300px;overflow:hidden"><div style="height:40px"></div>' \
                  '<div id="w"><div style="float:left;width:20px;height:10px"></div>' \
                  '<div style="clear:left;height:5px"></div></div></div>')
  end

  # …a cleared box whose float is one an ANCESTOR inherited, which a measure of the box alone never meets.
  it 'clears a float its own measure cannot see' do
    %w[30px 61px].each do |h|
      expect_layout(%(<div style="width:300px;overflow:hidden"><div style="float:left;width:100px;height:#{h}"></div>) +
                    '<div style="height:40px"></div><div><div style="clear:left;margin-top:20px;height:5px"></div>' \
                    '<div style="height:3px"></div></div></div>')
    end
    expect_layout('<div style="width:300px;overflow:hidden"><div style="float:left;width:100px;height:30px"></div>' \
                  '<div style="height:40px;margin-bottom:10px"></div>' \
                  '<div><div style="clear:left;margin-top:-10px;height:5px"></div></div></div>')
  end

  # A float written in INLINE content — beside bare text, inside a `<span>`, mid-paragraph — is a marker in the run
  # stream: native places it where the flow reaches it (the top of the line it interrupts, beside the floats
  # already there) and the rest of that line, and every line after it, routes around it.
  it 'matches a float written in inline content' do
    [
      '<div style="overflow:hidden"><div style="float:left;width:50px;height:50px"></div>text after</div>',
      '<div style="width:300px"><span style="float:left">f</span>aaa bbb</div><p>after</p>',
      '<div style="width:300px">aaa <span style="float:right;width:250px;height:10px"></span>bbb ccc</div>',
      '<div style="width:300px">aaa <span>b<span style="float:left;width:30%;height:15px"></span>bb</span> ccc</div>',
      '<div style="width:300px">aaa <span style="float:left;width:50px;height:20px"></span>bbb <span style="display:inline-block;width:10px;height:5px"></span></div>',
      '<div style="width:300px">aaaa bbbb cccc dddd eeee ffff gggg hhhh iiii jjjj kkkk <div style="float:left;width:60px;height:60px;margin:4px 6px">x</div>llll mmmm nnnn</div>',
      '<div style="width:300px;overflow:hidden">x<span style="float:left;height:80px">f</span></div><p>after</p>',
      '<div style="width:400px"><span style="display:inline-block">aa <span style="float:left">fl oat</span>bb</span></div>',
      '<table><tr><td>aa <span style="float:right;width:40px;height:10px"></span>bb</td></tr></table>',
      # …a float in a RELATIVE inline moves with the inline's content (Chrome: 10, 5), the block holding nothing
      # else included
      '<div style="width:400px">aa <span style="position:relative;left:10px;top:5px"><span style="float:left;width:20px;height:20px"></span>bb</span></div>',
      '<div><span style="position:relative;left:10px"><span style="float:left;width:20px;height:20px">x</span></span></div>',
      # …and an out-of-flow box waiting on an inline's opening edge steps back with the pen a left float moved
      '<div style="width:300px;position:relative">aa <span style="padding-left:10px"><span style="position:absolute">abs</span><span style="float:left;width:30px;height:20px"></span>bbb</span></div>'
    ].each {|body| expect_layout(body) }
  end

  # §9.5.1 rule 8 puts a float as high as it goes, and §9.5 says what then happens to its line: "a float can be placed
  # on the current line if there's room", the line box is shortened, and what the line already holds moves past a LEFT
  # float — "aaa" goes to 50 beside a 50px float written after it. A float with no room beside what its line holds goes
  # under the line, which keeps the content it had and goes on beside the floats it had; every float after it goes
  # under too (rule 5). The line's alignment, indent and direction work in the shortened line. Chrome's figures (x, y),
  # which Firefox shares.
  it 'moves what a line holds past a left float written on it, or puts the float under the line' do
    f = ->(id, side, w) { %(<span id="#{id}" style="float:#{side};width:#{w}px;height:20px"></span>) }
    {
      %(aaa #{f['f', :left, 50]}<span id="b">bbb</span>)                                        => {f: [0, 0], b: [81.14, 0]},
      %(<span id="a">aaa</span>#{f['f', :left, 24]}<span id="b">bbb</span>)                      => {a: [24, 0], f: [0, 0], b: [50.7, 0]},
      %(<span id="ib" style="display:inline-block;width:40px;height:10px"></span>#{f['f', :left, 50]}<span id="c">ccc</span>) => {ib: [50, 4], c: [90, 0]},
      %(<span style="display:block;width:100px">aaaa bbbb #{f['f', :left, 60]}<span id="c">cc</span></span>) => {f: [0, 18], c: [80.08, 0]},
      %(<span style="display:block;width:100px">aaaa bbbb #{f['f', :right, 60]}<span id="c">cc</span></span>) => {f: [40, 18], c: [80.08, 0]},
      %(<span style="display:block;width:100px;white-space:nowrap">aaaa bbbb #{f['f', :left, 60]}<span id="c">cc</span></span>) => {f: [0, 18], c: [80.08, 0]},
      %(<span style="display:block;width:120px">aaaa #{f['f', :left, 60]}<span id="b">bbbb cccc dddd eeee</span></span>) => {f: [0, 0], b: [0, 18]},
      %(<span style="display:block;text-align:center"><span id="a">aaa</span> #{f['f', :left, 50]}<span id="b">bbb</span></span>) => {a: [146.06, 0], b: [177.22, 0]},
      %(<span style="display:block;direction:rtl"><span id="a">aaa</span> #{f['f', :left, 50]}<span id="b">bbb</span></span>) => {a: [242.14, 0], b: [273.3, 0]},
      %(<span style="display:block;text-indent:20px"><span id="a">aaa</span> #{f['f', :left, 50]}bbb</span>) => {a: [70, 0]},
      %(aaa #{f['f', :left, 50]}#{f['g', :left, 30]}<span id="b">bbb</span>)                     => {g: [50, 0], b: [111.14, 0]},
      %(aaa <span id="s" style="padding-left:5px">bb#{f['f', :left, 50]}cc</span>)              => {s: [81.14, 0]},
      %(<span style="display:block;position:relative">aaa #{f['f', :left, 50]}<span id="o" style="position:absolute">x</span>bbb</span>) => {o: [81.14, 0]}
    }.each do |shape, chrome|
      body = %(<div style="display:flow-root;width:300px;font:16px sans-serif">#{shape}</div>)
      got = with_simulated_session(page(body)) do |session|
        session.visit '/'
        session.evaluate_script("Object.fromEntries([...document.querySelectorAll('[id]')].map((e) => [e.id, [e.getBoundingClientRect().x, e.getBoundingClientRect().y]]))")
      end
      chrome.each do |id, (x, y)|
        expect(got[id.to_s][0]).to be_within(0.05).of(x), "#{shape}: ##{id} x #{got[id.to_s][0]}, Chrome #{x}"
        expect(got[id.to_s][1]).to be_within(0.05).of(y), "#{shape}: ##{id} y #{got[id.to_s][1]}, Chrome #{y}"
      end
      expect_layout(body)
    end
  end

  # …and a RELATIVE one in inline content lays out through the same hook, which is a second gate from the block
  # arm's and had to be opened with it.
  it 'lays out a relative float in inline content' do
    keep = '<div style="width:300px">aaa <span style="float:left;width:50px;height:20px"></span>bbb</div>'
    expect_layout(keep)
    expect_layout(keep.sub('<div style="width:300px">', '<div style="width:300px;overflow:hidden">')
                      .sub('float:left;', 'float:left;position:relative;left:9px;top:6px;'))
  end

  # A line too narrow for what is about to go on it DROPS below the float squeezing it (§9.5, "if a shortened
  # line box is too small to contain any content…") — and a ZERO-width first run is still a request. Read as
  # "no request", a line opening on a `<span>` that held only a ZWSP never asks; the span goes down as placed and
  # the word after it can no longer drop the line either. With a `text-indent` the band cannot hold even the
  # indent, and the line overflows the float where Chrome puts it below: 22 against 82.
  #
  # WITHOUT the indent the same shape was 22 here and 82 in Chrome: the break after the span that ENDS in the
  # ZWSP was not taken (`BREAK_AFTER_RE` was JS `\s`, which does not match U+200B), so `ddd` stayed glued to
  # it. It takes it now. Still a gap: a U+200B INSIDE a word is no opportunity here (`a&#8203;ddd` in a
  # 30px block is one 22px line here and two in Chrome), and `floatBand` clamps a band at zero, so a zero-width run fits
  # even the narrowest one and native does not count the run AFTER it as what has to fit.
  it 'drops a line whose zero-width first run leaves no room for the indent (Chrome: 82)' do
    float = '<div style="float:right;width:90px;height:60px"></div>'
    {
      'text-indent:9px;' => 82,
      '' => 82
    }.each do |indent, chrome|
      body = %(<div style="width:80px;font:16px monospace;#{indent}">#{float}<div id="t" style="width:40px"><span>&#8203;</span>ddd</div></div>)
      expect_layout(body)
      session = simulated_session(page(body))
      session.visit '/'
      h = session.evaluate_script("document.getElementById('t').getBoundingClientRect().height")
      expect(h).to be_within(0.05).of(chrome), "#{body}: #t height"
    end
  end

  # …and what taking the band FIRST did for the hyphen. A soft hyphen's "show `-` or not" was decided from the
  # room on the line BEFORE an empty line dropped below the float, so it was decided for a band the piece never
  # sat in. It stayed invisible while a zero-width piece never asked to drop; the day it did (the fix above),
  # `&shy;ddd` under a 9px indent decided "hyphen" against a band of no width, drew `-` on the line it dropped
  # to, and `ddd` no longer fitted beside it — 104 where Chrome says 82, one whole extra line. It had been there
  # for pieces WITH width all along (`aa&shy;bb` beside a 70px float drew `aa-bb`, 48 wide where Chrome's is
  # 38.41 — the same height, so no height saw it).
  # The figures here are Chrome's own.
  it 'decides a soft hyphen on the band the piece lands on, not the one it dropped from (Chrome: 82 / 38.41)' do
    {
      '<div style="width:80px;font:16px monospace;text-indent:9px"><div style="float:left;width:90px;height:60px"></div>' \
      '<div id="t" style="width:40px"><span id="s">&shy;ddd</span></div></div>' => [82, 1, 28.8],
      '<div style="width:80px;font:16px monospace"><div style="float:left;width:70px;height:60px"></div>' \
      '<div id="t" style="width:80px"><span id="s">aa&shy;bb</span></div></div>' => [82, 1, 38.4]
    }.each do |body, (height, fragments, width)|
      session = simulated_session(page(body))
      session.visit '/'
      got = session.evaluate_script("(() => { const s = document.getElementById('s'); return [document.getElementById('t').getBoundingClientRect().height, s.getClientRects().length, s.getBoundingClientRect().width]; })()")
      expect(got[0]).to be_within(0.05).of(height), "#{body}: #t is #{got[0]} tall (Chrome #{height})"
      expect(got[1]).to eq(fragments), "#{body}: #s has #{got[1]} fragments (Chrome #{fragments}) — a lone `-` line is the regression"
      expect(got[2]).to be_within(0.05).of(width), "#{body}: #s is #{got[2]} wide (Chrome #{width}) — `aa-bb` drew a hyphen it should not"
    end
  end

  # A `nowrap` / `pre` block's line never drops below a float: it stays beside the float, and overflows (Chrome: 22 for
  # the block) — an ATOMIC on it, and a word of a `white-space: normal` span in it, a wide character's included
  # (Chrome and Firefox), which is the block's line all the same.
  it 'keeps a nowrap line beside a float, an atomic or a wrapping span on it' do
    [['5px', ''], ['20px', ''], ['0', 'text-indent:9px;'], ['0', ''], ['w', ''], ['あ', '']].each do |w, indent|
      %w[nowrap pre].each do |ws|
        content = w.end_with?('px') || w == '0' ? %(<span style="display:inline-block;width:#{w};height:5px"></span>) : %(<span style="white-space:normal">#{w}</span>)
        body = %(<div style="width:80px;font:16px monospace;white-space:#{ws};#{indent}"><div style="float:left;width:90px;height:60px"></div>) +
               %(<div id="t">#{content}</div></div>)
        expect_layout(body)
        session = simulated_session(page(body))
        session.visit '/'
        # (…the line's first box at the float's edge, not under it — the line's height the CJK fallback face's,
        # 24 in Chrome and a gap of its own here, so the height asked only of the others)
        h, x = session.evaluate_script("[document.getElementById('t').getBoundingClientRect().height, document.getElementById('t').firstChild.getBoundingClientRect().x]")
        expect(h).to be_within(0.05).of(22), "#{body}: #t height #{h}, Chrome 22" unless w == 'あ'
        expect(x).to be_within(0.05).of(90), "#{body}: the content at x #{x}, Chrome 90" unless w == '0'
      end
    end
  end

  # A float that is itself, or holds, a box of a VENDOR `position` (`-webkit-sticky`), or holds an orphan
  # `display: table-row` in an inline-block — shapes a walk once refused.
  it 'places a float holding a -webkit-sticky box or an orphan table row' do
    sticky = '<span style="display:inline-block"><div style="position:-webkit-sticky;width:9px;height:4px"></div>t</span>'
    row    = '<span style="display:inline-block"><div style="display:table-row"><span>aa bb</span></div></span>'
    [
      %(<div style="width:300px;overflow:hidden"><div style="float:left">#{sticky}</div></div>),
      %(<div style="width:300px;overflow:hidden"><div style="float:left;width:200px">#{sticky}</div></div>),
      %(<div style="width:300px;overflow:hidden"><div style="float:left">#{row}</div></div>),
      %(<div style="width:300px;overflow:hidden"><div style="float:left;width:200px">#{row}</div></div>),
      '<div style="width:300px">aaa <span style="float:left;position:-webkit-sticky;width:50px;height:20px"></span>bbb</div>',
      '<div style="width:300px;overflow:hidden"><div style="float:left;position:-webkit-sticky;width:50px;height:50px"></div>t</div>',
      %(<div style="width:300px">aaa <span style="float:left">#{sticky}</span>bbb</div>)
    ].each {|body| expect_layout(body) }
  end

  # A float is placed no higher than the one before it (CSS 2.1 §9.5.1, rule 5), though a gap above would take it; and one
  # of no width is in the way of nothing, not even of one wider than the box.
  it 'places a float no higher than the last' do
    expect_boxes(
      '<div class="m" style="float:left;width:200px;height:20px"></div><div class="m" style="float:left;width:200px;height:20px"></div><div class="m" style="float:left;width:50px;height:20px"></div><div class="m" style="float:left;width:50px;height:20px"></div>' =>
        [[0, 0, 200, 20], [0, 20, 200, 20], [200, 20, 50, 20], [250, 20, 50, 20]],
      '<div class="m" style="float:left;width:200px;height:20px"></div><div class="m" style="float:right;width:200px;height:20px"></div><div class="m" style="float:left;width:50px;height:20px"></div>' =>
        [[0, 0, 200, 20], [100, 20, 200, 20], [0, 20, 50, 20]],
      '<div class="m" style="float:left;width:0;height:40px"></div><div class="m" style="float:left;width:400px;height:20px"></div>' =>
        [[0, 0, 0, 40], [0, 0, 400, 20]]
    )
  end

  # A float asks which band has room for it of the floats that end below it alone: a page of thousands is laid out in the
  # time of its floats, not of their pairs (3,000 took 3.6 seconds, and take a fiftieth of one).
  it 'lays out thousands of floats in no more than their time' do
    session = simulated_session(page('<div style="float:left;width:40px;height:20px"></div>' * 3000))
    session.visit '/'
    from = Process.clock_gettime(Process::CLOCK_MONOTONIC)
    expect(session.evaluate_script('document.documentElement.scrollHeight')).to eq(2400)
    expect(Process.clock_gettime(Process::CLOCK_MONOTONIC) - from).to be < 1
  end

  # A float whose margin box has no width shortens no line and moves no box beside it.
  it 'narrows nothing beside a float of no width' do
    expect_boxes(
      '<div style="float:left;width:0;margin-left:9px;height:30px"></div><div style="width:20px"><span class="m">aaaa</span></div>' =>
        [[0, 30, 38, 22]],
      '<div style="border:1px solid"><div style="float:left;margin:15px 0 0"></div></div><span class="m">a</span>' =>
        [[0, 2, 10, 22]],
      '<div style="float:left;width:0;height:30px"></div><div class="m" style="overflow:hidden;width:400px;height:20px"></div>' =>
        [[0, 0, 400, 20]]
    )
  end

  # A box that establishes a formatting context keeps its BORDER box off the floats (CSS 2.1 §9.5): its margin is counted
  # from the edge of the block it is in, and may lie under the float — but a first child that a float pushes down has its
  # margin in no one else's.
  it 'lets the margin of a box beside a float lie under the float' do
    expect_boxes(
      '<div style="float:left;width:50px;height:50px"></div><div class="m" style="overflow:hidden;margin-left:2px;height:20px"></div>' =>
        [[50, 0, 250, 20]],
      '<div style="float:left;width:50px;height:50px"></div><div class="m" style="overflow:hidden;margin-left:70px;height:20px"></div>' =>
        [[70, 0, 230, 20]],
      '<div style="float:right;width:50px;height:50px"></div><div class="m" style="overflow:hidden;margin:0 2px;height:20px"></div>' =>
        [[2, 0, 248, 20]],
      '<div style="float:left;width:50px;height:50px"></div><div class="m" style="display:flex;margin-left:2px;height:20px"></div>' =>
        [[50, 0, 250, 20]],
      '<div style="float:left;width:50px;height:50px"></div><table class="m" style="margin-left:2px;border-spacing:0"><tr><td style="padding:0">x</table>' =>
        [[50, 0, 10, 22]],
      '<div class="m"><div style="float:left;width:250px;height:50px"></div><div class="m" style="overflow:hidden;margin:10px 0;width:100px;height:20px"></div></div>' =>
        [[0, 0, 300, 70], [0, 50, 100, 20]],
      '<div style="float:left;width:290px;height:50px"></div><div class="m" style="display:grid;border:10px solid"><div class="m">abc</div></div>' =>
        [[0, 50, 300, 42], [10, 60, 280, 22]]
    )
  end

  # …below the floats where they leave it less than nothing: those of the two sides overlapping, or one wider than the block
  # (Firefox; Chrome leaves a box beside one such float alone, 0 wide past its edge).
  it 'puts a box below floats that overlap across the block' do
    inline_blocks = '<i style="display:inline-block;width:30px;height:12px"></i>' * 6
    expect_boxes(
      %(<div style="width:120px"><div style="float:left;width:100px;height:70px"></div><div style="float:right;clear:both;width:45px;height:30px"></div><div class="m" style="overflow:hidden">#{inline_blocks}</div></div>) =>
        [[0, 70, 75, 66]],
      '<div style="width:90px"><div style="float:right;width:100px;height:20px"></div><div class="m" style="overflow:hidden">text</div></div>' =>
        [[0, 20, 90, 22]]
    )
  end

  # …and is tried at the widths the floats leave with one layout at the last: a thread of comments, each beside its avatar and
  # a wider box under that, takes the time of its comments (it was laid out in every combination of the two widths).
  it 'lays out boxes nested beside floats in no more than their time' do
    open = '<div style="float:left;width:20px;height:20px"></div><div style="float:left;clear:left;width:30px;height:9px"></div><div style="overflow:hidden">reply'
    session = simulated_session(page(%(<div style="width:5000px">#{open * 24}#{'</div>' * 24}</div>)))
    session.visit '/'
    from = Process.clock_gettime(Process::CLOCK_MONOTONIC)
    expect(session.evaluate_script('document.documentElement.scrollHeight')).to eq(768)
    expect(Process.clock_gettime(Process::CLOCK_MONOTONIC) - from).to be < 1
  end

  # An empty inline box starts where its line does, past a float that comes after it — as does an out-of-flow one.
  it 'moves an empty inline box past a left float that follows it' do
    expect_boxes(
      '<span class="m"></span><div style="float:left;width:50px;height:50px"></div>' =>
        [[50, 0, 0, 0]],
      '<span class="m"><div style="float:left;width:50px;height:50px"></div></span>' =>
        [[50, 0, 0, 0]],
      '<div style="text-align:center"><span class="m"></span><div style="float:left;width:50px;height:50px"></div></div>' =>
        [[175, 0, 0, 0]],
      '<b class="m"><i class="m"></i><div style="float:left;width:50px;height:50px"></div></b><div style="float:left;width:50px;height:50px"></div>' =>
        [[100, 0, 0, 0], [100, 0, 0, 0]],
      '<div style="width:200px"><b class="m" style="position:absolute">b</b><div style="float:left;width:50px;height:20px"></div>c</div>' =>
        [[50, 0, 10, 22]]
    )
  end

  # An empty box that clears (a hand-written clearfix) goes to the bottom of the floats and no lower: the margin above it
  # stays above it, and its own start a run of their own there, in the block's height (CSS 2.2 §8.3.1, §9.5.2). Past the
  # floats already, it takes no clearance, and its margins collapse as any do.
  it 'puts an empty box that clears at the bottom of the floats, whatever margin is above it' do
    page = lambda {|clearing, float: 60, after: '', margin: 12|
      %(<div style="width:200px"><div style="float:left;width:50px;height:#{float}px"></div><p style="margin:0 0 #{margin}px">text</p><div class="m" style="clear:both;#{clearing}"></div>#{after}</div><div class="m">after</div>)
    }
    expect_boxes(
      page.call('')                                                                             => [[0, 60, 200, 0], [0, 60, 300, 22]],
      page.call('margin:10px 0 25px')                                                           => [[0, 60, 200, 0], [0, 75, 300, 22]],
      page.call('margin:10px 0 20px', after: '<p class="m" style="margin:15px 0">x</p>')        => [[0, 60, 200, 0], [0, 70, 200, 22], [0, 107, 300, 22]],
      page.call('', margin: 45)                                                                 => [[0, 67, 200, 0], [0, 67, 300, 22]],
      page.call('', float: 25)                                                                  => [[0, 34, 200, 0], [0, 34, 300, 22]]
    )
  end

  # A box as wide as the band beside a float and its own negative margins stands beside it only where the band is no less than
  # those margins come to: a `margin: 0 -10px` row goes below a float that leaves it under 20px.
  it 'puts a box of negative margins below a float that leaves it less than they come to' do
    page = lambda {|float, style|
      %(<div style="width:200px"><div style="float:left;width:#{float};height:20px"></div><div class="m" style="height:9px;margin:0 -10px;#{style}"></div></div>)
    }
    expect_boxes(
      page.call('100%', 'display:flex')                       => [[-10, 20, 220, 9]],
      page.call('181px', 'overflow:hidden')                   => [[-10, 20, 220, 9]],
      page.call('179px', 'overflow:hidden')                   => [[179, 0, 21, 9]],
      page.call('190px', 'overflow:hidden;width:min-content') => [[190, 0, 0, 9]]
    )
  end

  # Whether a first child's margin is its parent's is asked of the parent's own floats, where they would be alone: the measure
  # that asks has no float of a box around it in hand, and a page the two answered apart on was not laid out at all.
  it 'keeps the margin of a first child a float pushes down, its own block\'s or one of a box around it' do
    expect_boxes(
      '<div style="width:200px"><div style="float:left;width:150px;height:50px"></div><p style="margin:0;height:15px"></p><div class="m"><div style="float:left;width:100px;height:60px"></div><div class="m" style="overflow:hidden;width:150px;height:15px;margin-top:10px"></div></div></div>' =>
        [[0, 15, 200, 110], [0, 110, 150, 15]],
      '<div style="width:200px"><div style="float:left;width:30px;height:90px"></div><p style="margin:0;height:15px"></p><div class="m"><div style="float:left;width:20px;height:40px"></div><div style="float:left;width:160px;height:50px"></div><div class="m" style="overflow:hidden;width:60px;height:15px;margin-top:10px"></div></div></div>' =>
        [[0, 25, 200, 15], [50, 25, 60, 15]],
      '<div style="width:200px"><div style="float:left;width:120px;height:40px"></div><div class="m"><div class="m" style="overflow:hidden;margin-top:20px;width:100px;height:15px"></div></div></div>' =>
        [[0, 0, 200, 55], [0, 40, 100, 15]],
      '<div style="width:200px"><p style="margin:0;height:9px"></p><div style="float:left;width:20px;height:40px"></div><div style="float:left;clear:left;width:150px;height:55px"></div><div class="m"><div class="m" style="overflow:hidden;margin-top:20px;width:100px;height:35px"></div></div></div>' =>
        [[0, 9, 200, 35], [20, 9, 100, 35]]
    )
  end

  # …and that margin is spent on the way down: the box stands at the floats' bottom, however large it is or below zero.
  it 'spends the margin of a first child a float pushes down' do
    page = lambda {|margin|
      %(<div style="width:200px"><div class="m"><div style="float:right;width:40px;height:20px"></div><div class="m" style="overflow:hidden;width:190px;height:10px;margin-top:#{margin}px"></div></div></div>)
    }
    expect_boxes(
      page.call(30)  => [[0, 0, 200, 30], [0, 20, 190, 10]],
      page.call(-10) => [[0, 0, 200, 30], [0, 20, 190, 10]],
      '<div style="display:flow-root;width:200px"><div style="float:right;width:40px;height:50px"></div><div class="m" style="margin-top:40px"><div class="m" style="overflow:hidden;width:190px;height:10px;margin-top:30px"></div></div></div>' =>
        [[0, 40, 200, 20], [0, 50, 190, 10]]
    )
  end

  # The band beside stacked floats is taken over the least height the box can have, whatever its width — which the height an
  # item of a flex container's column declares is not where its `flex-basis` sizes it, nor the heights of a wrapping column's
  # items one on top of the other.
  it 'puts a flex column no shorter than it is beside the float it fits' do
    page = lambda {|style, items|
      %(<div style="width:200px"><div style="float:left;width:40px;height:20px"></div><div style="float:left;clear:left;width:60px;height:45px"></div><div class="m" style="overflow:hidden"><div style="display:flex;flex-flow:#{style}">#{items}</div></div></div>)
    }
    expect_boxes(
      page.call('column', '<div style="flex:1;height:30px"></div>')                                                                                 => [[40, 0, 160, 0]],
      page.call('column', '<div style="flex:1 1 calc(10% + 0px);height:30px"></div>')                                                               => [[40, 0, 160, 0]],
      page.call('column', '<div style="flex:1 1 0;overflow:auto;float:right;height:30px"></div>')                                                   => [[40, 0, 160, 0]],
      page.call('column wrap;max-height:25px', '<div style="height:12px;width:9px"></div><div style="height:15px;width:9px"></div>')                => [[40, 0, 160, 15]],
      '<div style="width:200px"><div style="float:left;width:40px;height:20px"></div><div style="float:left;clear:left;width:60px;height:45px"></div><div class="m" style="display:flex;flex-flow:column wrap"><div style="margin:-30px 0"></div><div style="height:40px;width:9px"></div></div></div>' =>
        [[40, 0, 160, 0]]
    )
  end

  # What a shrink-to-fit box wants for its floats is the widest row they make: one that clears starts another, a box with a
  # formatting context of its own stands beside them, and one a negative margin pulls out of the row takes nothing from it.
  it 'fits a box to the rows its floats make' do
    expect_boxes(
      '<div class="m" style="float:left"><div style="float:left;width:50px;height:50px"></div><div style="float:right;width:30px;height:9px"></div><div style="float:left;width:50px;height:50px"></div></div>' =>
        [[0, 0, 130, 50]],
      '<div class="m" style="float:left"><div style="float:left;width:50px;height:50px"></div><div style="float:left;clear:left;width:70px;height:9px"></div></div>' =>
        [[0, 0, 70, 59]],
      '<div class="m" style="float:left"><div style="float:left;width:50px;height:50px"></div><div style="overflow:hidden">abc</div></div>' =>
        [[0, 0, 79, 50]],
      '<div class="m" style="float:left"><div style="float:left;margin-left:-100px;width:30px">b</div><div style="float:left">b</div></div>' =>
        [[0, 0, 10, 22]],
      '<div class="m" style="float:left">a <b style="float:left;width:50px;height:9px"></b><b style="float:left;clear:left;width:70px;height:9px"></b>c</div>' =>
        [[0, 0, 99, 31]],
      '<div class="m" style="float:left">a <b style="float:left;width:50px;height:9px"></b><b style="float:right;width:40px;height:9px"></b><b style="float:right;clear:both;width:70px;height:9px"></b>c</div>' =>
        [[0, 0, 119, 31]],
      '<div class="m" style="float:left;width:min-content;white-space:nowrap">a <b style="float:left;width:50px;height:9px"></b>c</div>' =>
        [[0, 0, 50, 31]]
    )
  end

  # A float in the middle of a word narrows the line the word is on, and one the word no longer fits takes the word and the
  # float down with it: the break falls before the word, or the line drops below the float in its way. Chrome and Firefox.
  it 'takes a float down with the word it is in' do
    float = ->(style) { %(<b style="display:block;float:left;#{style}"></b>) }
    page  = ->(content, style = '') { %(<div style="overflow:hidden;width:200px;font:16px/20px monospace;#{style}">#{content}</div>) }
    m     = '<i class="m" style="font-style:normal">'

    expect_boxes(
      # (…the word's two halves; it stays where it fits beside the float)
      page.call("aaaa bbbb #{m}xo</i>#{float.call('width:70px;height:30px')}#{m}words</i> dd")                                          => [[70, 19, 19, 22], [89, 19, 48, 22]],
      page.call("aa #{m}xo</i>#{float.call('width:70px;height:30px')}#{m}words</i> dd")                                                 => [[99, -1, 19, 22], [118, -1, 48, 22]],
      # (…a right one, one of no height, and one the next line has no room for)
      page.call("aaaa bbbb #{m}xo</i>#{float.call('float:right;width:70px;height:30px')}#{m}words</i> dd")                              => [[0, 19, 19, 22], [19, 19, 48, 22]],
      page.call("aaaa bbbb #{m}xo</i>#{float.call('width:70px;height:0')}#{m}words</i> dd")                                             => [[96, -1, 19, 22], [115, -1, 48, 22]],
      page.call("a#{float.call('float:right;width:110px;height:30px')}a #{m}words</i>#{float.call('width:30px;height:9px')}#{m}xo</i>") => [[30, 29, 48, 22], [78, 29, 19, 22]],
      # (…before an image, which leaves the word, and in text that keeps its spaces)
      page.call("aaaa bbbb #{m}xo</i>#{float.call('width:70px;height:30px')}<img class=m style=\"width:48px;height:9px\">")             => [[166, -1, 19, 22], [70, 27, 48, 9]],
      page.call("aaaa bbbb #{m}xo</i>#{float.call('width:70px;height:30px')}#{m}words</i> dd", 'white-space:pre-wrap')                  => [[70, 19, 19, 22], [89, 19, 48, 22]]
    )
  end
end
