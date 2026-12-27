# frozen_string_literal: true

require 'capybara/simulated'
require 'rack'
require_relative 'support/session_teardown'
require_relative 'support/layout_golden'

# Shapes Chrome and Firefox lay out alike, each held to its golden, which has a note of either browser's figure wherever
# that is another one (`script/golden_vs_browsers.rb`): what is left of those is where the two part.
RSpec.describe 'layout as Chrome and Firefox have it' do
  def page(body)
    html = %(<!doctype html><html><head><meta charset="utf-8"></head><body style="margin:0">#{body}</body></html>)
    Rack::Builder.new { run ->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [html]] } }.to_app
  end

  def expect_layouts(*bodies) = bodies.each {|body| expect_layout_golden(body) }

  # A block of 16px monospace, whose characters are 9.6px wide.
  def lines(css, content) = %(<div style="font:16px monospace;#{css}">#{content}</div>)

  describe 'where a line breaks' do
    it 'breaks at a zero-width space and after a space of a fixed width' do
      expect_layouts(
        lines('width:30px', 'aaa&#8203;bbb'),
        lines('width:50px', 'aaa&#8195;bbb'),
        lines('width:40px', 'aaa&#8202;&#8201;bbb'),
        lines('width:30px;text-align:right', 'aaa&#8195;bbb'),
        lines('width:min-content', 'aaa&#8195;bbb'),
        lines('width:min-content', 'aaa&#8203;bbb'),
        lines('width:40px;overflow-wrap:anywhere', 'aaaaaa&#8203;bbb'),
        # …but not before one, whatever ended there
        lines('width:20px', 'aa-<i>&#8203;aa</i>'),
        lines('width:20px', 'aa-<i>&#8195;aa</i>'),
        # …an atomic's own opportunity aside, which only a zero-width one takes away
        lines('width:20px', '<b style="display:inline-block;width:20px;height:5px"></b>&#8195;aa'),
        lines('width:20px', '<b style="display:inline-block;width:15px;height:5px"></b>&#8203;aa')
      )
    end

    it 'breaks at a <wbr> wherever the line is' do
      expect_layouts(
        lines('width:6px', '<wbr>aaa'),
        lines('width:6px', 'x<br><wbr><b style="display:inline-block;width:10px;height:4px"></b>'),
        lines('width:6px', '<span style="padding-left:3px"><wbr>aaa</span>'),
        lines('width:6px', '<wbr> aaa'),
        lines('width:6px;overflow-wrap:anywhere', '<wbr>aa'),
        lines('width:70px', 'aaa <span style="padding-left:30px"><wbr>b</span>'),
        lines('width:min-content', '<span style="padding-left:3px"></span><wbr>aaa')
      )
    end

    it 'breaks after every space of a break-spaces line, and hangs none' do
      expect_layouts(
        lines('width:60px;white-space:break-spaces', 'aaaa      bbbb'),
        lines('width:60px;white-space:break-spaces', 'aaaaaa bb          '),
        lines('width:60px;white-space:break-spaces', 'aaaaaaa bb'),
        lines('width:60px;white-space:break-spaces;text-align:right', 'aaaa      bbbb'),
        lines('width:60px;white-space:break-spaces', 'aa <b>    </b>  bbbb'),
        lines('width:60px;white-space:break-spaces', 'aa  <i style="display:inline-block;width:30px;height:4px"></i>   b'),
        lines('width:100px;white-space:break-spaces;text-align:justify', 'aa bb   cc dd ee ff gg hh ii')
      )
    end

    it 'breaks before a break-spaces space the line has no room for, where something gives it the opportunity' do
      editor = 'white-space:break-spaces;overflow-wrap:anywhere'
      expect_layouts(
        # …an emergency break, but not in the word before it
        lines("width:30px;#{editor}", 'ccc dd'),
        lines("width:48px;#{editor}", 'a hello b'),
        lines("width:48px;#{editor}", 'hello world again'),
        lines("width:6px;#{editor}", 'ccc  - ee'),
        # …an atomic's or a <wbr>'s
        lines('width:30px;white-space:break-spaces', '<i style="display:inline-block;width:30px;height:5px"></i>  a'),
        lines('width:6px;white-space:break-spaces', ' bb<wbr>  bb'),
        # …and with the edges that close after it
        lines('width:40px;white-space:break-spaces', '<span style="padding-right:12px">bb  </span> bb'),
        # (…a tab as wide as the line it starts makes it)
        lines('width:min-content;white-space:break-spaces', "ccc \tbb "),
        lines('width:min-content;white-space:break-spaces', "aaaa bb\tcc"),
        lines('width:100px;white-space:break-spaces;text-align:justify', "aaaa\tbbbb cccc"),
        lines('width:50px;white-space:break-spaces', '「東」   &amp;'),
        lines('width:60px;white-space:nowrap', 'foo <span style="white-space:break-spaces">東 a</span>'),
        lines('width:35px;white-space:break-spaces', 'aa&#x3000; bb cc')
      )
    end

    it 'breaks after an ideographic space, which hangs, and never before one' do
      expect_layouts(
        lines('width:6px', 'a&#x3000;b'),
        lines('width:min-content', 'aa bb&#x3000;cc'),
        lines('width:min-content', '漢&#x3000;字&#x3000;&#x3000;漢'),
        lines('width:48px', '漢字漢&#x3000;字'),
        lines('width:16px', '漢<b>&#x3000;</b>字'),
        lines('width:20px;overflow-wrap:anywhere', 'aaa&#x3000;b'),
        lines('width:20px;word-break:break-all', 'aaa&#x3000;b'),
        lines('width:60px;white-space:break-spaces', '漢字漢&#x3000;b'),
        lines('width:50px', 'aaaa &#x3000;。bb'),
        lines('width:60px', 'aaaa &#x3000;。bb'),
        lines('width:50px', '漢漢&#x3000;。漢'),
        lines('width:min-content', '漢&#x3000;。漢')
      )
    end

    # CSS Text 3 §4.1.3
    it 'removes a newline beside a zero-width space' do
      expect_layouts(
        lines('width:6px', "a\n&#8203;a"),
        lines('float:left', "aa\n&#8203;bb"),
        lines('float:left', "aa&#8203; \n bb"),
        lines('float:left;white-space:nowrap', "aa\n&#8203;bb"),
        lines('float:left', 'aa &#8203;bb'),
        lines('width:80px;text-align:justify', "&#8203;\n&#8203;a bb ccc dd"),
        lines('width:min-content', "aa&#8203;\nbb cc"),
        %(<table style="width:10px;font:16px monospace"><tr><td>foo/&#8203;\nbar</td></tr></table>)
      )
    end

    it 'breaks after a wrapping run\'s space in a block that does not wrap' do
      expect_layouts(
        lines('width:80px;white-space:nowrap', '<span style="white-space:normal">a </span>x<span style="white-space:normal">bbbbbbbb</span>'),
        lines('width:80px;white-space:pre', '<span style="white-space:pre-wrap">a </span><span style="white-space:pre">x</span><span style="white-space:normal">bbbbbbbb</span>'),
        lines('width:80px', '<span style="white-space:pre-wrap">a </span><span style="white-space:nowrap">x</span>bbbbbbbb')
      )
    end

    it 'takes the end of an overflow-wrap word along with what is glued to it' do
      expect_layouts(
        lines('width:50px;overflow-wrap:anywhere', 'aaaa<span style="white-space:nowrap">bb cc</span>dd'),
        lines('width:min-content;overflow-wrap:anywhere', 'aaaa<span style="white-space:nowrap">bb cc</span>dd'),
        lines('width:min-content', '<span style="overflow-wrap:anywhere">aaaa</span><span style="white-space:nowrap">bb</span>'),
        # …which what is before a hyphen or a zero-width space in it is not
        lines('width:50px;overflow-wrap:anywhere', 'x aa-b<span style="white-space:nowrap">cccc</span>'),
        lines('width:50px;overflow-wrap:break-word', 'x aa&#8203;b<span style="white-space:nowrap">cccc</span>')
      )
    end

    # (As the line has it, at the end of the text: Chrome's. Firefox has it there too, and counts its edges with nothing — but in
    # an inline box, where the two agree.)
    it 'counts an empty inline box after a space with the text before it' do
      expect_layouts(
        lines('width:min-content', 'aaa <span style="padding:0 5px"></span>bbbb'),
        lines('width:min-content', 'aaa <span style="margin:0 5px"></span>bbbb'),
        lines('width:min-content', 'aaa <b><span style="padding:0 5px"></span>bbbb</b>'),
        lines('width:min-content', '<span style="padding-left:3px">   </span><b style="display:inline-block;width:4px;height:4px"></b>'),
        lines('width:min-content', 'aaa <span style="padding:0 25px"></span>bbbb'),
        lines('width:min-content', 'aaa <span style="padding:0 5px"></span><span style="padding:0 5px"></span>bbbb'),
        lines('width:min-content', '<u>aaa <span style="padding:0 25px"></span>bbbb</u>'),
        # …and one beside an out-of-flow box with what follows
        lines('width:min-content', 'aaa <span style="padding:0 5px"><i style="position:absolute">q</i></span>bbbb'),
        lines('width:min-content', 'aaa <i style="position:absolute">q</i><span style="padding:0 5px"></span>bbbb')
      )
    end

    it 'counts the edge of an inline box before the space it starts with to the word before it' do
      expect_layouts(
        lines('width:min-content', 'aa<span style="padding-left:9px"> b</span>'),
        lines('width:min-content', 'a<span style="padding-left:9px"> bb</span>'),
        lines('width:min-content', '<i style="display:inline-block;width:30px"></i><span style="margin:0 4px"> b</span>'),
        lines('width:min-content', 'aa <span style="border:1px solid"> b</span>'),
        lines('width:min-content', '<span style="white-space:nowrap">a </span><span style="border:1px solid"> a</span>')
      )
    end

    it 'stands an opening edge between two collapsed spaces apart from the word after it' do
      expect_layouts(
        lines('width:min-content', 'i <span style="padding:0 5px"> <span>n</span></span>'),
        lines('width:min-content', 'aa <b style="padding-left:9px"> bb</b>')
      )
    end

    it 'has the box hold an empty inline box after a space that is content' do
      expect_layouts(
        lines('width:min-content;white-space:break-spaces', '&#12288;<span style="padding:0 3px"></span>'),
        lines('width:min-content;white-space:break-spaces', 'aaaa&#12288;<span style="padding:0 3px"></span>bb'),
        lines('width:min-content;white-space:break-spaces', 'aaaa <span style="padding:0 3px"></span>bb'),
        lines('width:min-content;white-space:break-spaces', 'aaaa <b style="padding:0 5px"><span style="padding:0 3px"></span>bb</b>'),
        lines('width:min-content;white-space:break-spaces', '<b style="padding-right:3px">&#12288;<span style="padding:0 3px"></span></b>'),
        # …and what comes after it no wider than itself
        lines('width:min-content;white-space:break-spaces', 'aaaa <span style="padding:0 3px"></span>bbbbbb'),
        lines('width:min-content;white-space:pre-wrap', 'aaaa <span style="padding:0 3px"></span>bbbbbb')
      )
    end
  end

  describe 'what stands on a line' do
    it 'gives the box around a <br> its line, as tall as its text' do
      expect_layouts(
        '<div style="width:300px"><span style="line-height:40px">a<br><br></span></div>',
        lines('', '<span><br>a</span>'),
        lines('', '<span><b><br></b>a</span>'),
        lines('', 'x <span><br>a</span>')
      )
    end

    it 'has a rectangle of no width for a preserved newline alone on its line' do
      expect_layouts(
        lines('width:200px;white-space:pre;text-align:center', "a<b>\n</b>\n<i>\nc</i>"),
        lines('width:60px;white-space:pre-wrap', "aaaa <b>\nx</b>"),
        lines('white-space:pre', "a<img style=\"width:5px;height:5px\">\nb"),
        lines('width:60px;white-space:pre-wrap', 'aaaa <b>    </b>bbbb'),
        %(<div dir="rtl" style="font:16px monospace;white-space:pre;width:160px">aaaa<b>\nx</b></div>)
      )
    end

    it 'has one rectangle for a line of vertical text' do
      expect_layouts(
        lines('writing-mode:vertical-lr;height:60px', 'aa bb cc dd'),
        lines('writing-mode:vertical-lr;height:60px;text-align:justify', 'aa bb cc dd'),
        '<div style="writing-mode:vertical-lr;width:200px;height:150px"><div style="font-size:24px">Ag</div></div>',
        '<div style="writing-mode:vertical-lr;width:200px;height:150px"><span style="font-size:24px">Ag</span>x</div>'
      )
    end

    it 'gives a box of white space hanging off a line that reorders its width' do
      expect_layouts(
        lines('width:60px;white-space:pre-wrap', "aa<b>  </b><i>  </i>\u05D0\u05D1 \u05D2\u05D3"),
        lines('width:60px;white-space:pre-wrap', "<u>\t</u>\u05D0\u05D1 x")
      )
    end

    it 'spreads a justified line over the gaps before each piece, not the ones left of it' do
      expect_layouts(
        lines('width:100px;text-align:justify', 'aa&nbsp;<b>bb</b> cc dd <i>ee</i> ff gg&nbsp;hh ii'),
        lines('width:100px;text-align:justify', 'aa <b style="display:inline-block;width:5px;height:5px"></b> bb cc dd ee'),
        lines('width:100px;text-align:justify;word-spacing:-9.6px', 'aa bb cc dd ee ff gg hh ii jj kk'),
        lines('width:100px;text-align:justify', 'aaaa<span style="white-space:pre"> </span> bbbb bbbb end')
      )
    end

    it 'raises a line for the face an ideographic or an ogham space is set in' do
      expect_layouts(
        '<div style="width:400px;font:20px Arial">a&#x3000;b</div>',
        '<div style="width:400px;font:20px serif">a&#x1680;b</div>',
        '<div style="width:400px;font:20px serif">a&#x2003;b</div>'
      )
    end

    it 'puts an out-of-flow box of a line of nothing beside the floats at its top alone' do
      floats = '<div style="float:right;width:60px;height:5px"></div><div style="float:left;width:60px;height:30px"></div>'
      expect_layouts(
        %(<div style="position:relative;width:100px">#{floats}<span style="position:absolute;width:10px;height:10px"></span></div>),
        %(<div style="position:relative;width:100px"><div>x</div>#{floats}<i style="position:absolute;width:10px;height:10px"></i><div>x</div></div>),
        %(<div style="position:relative;width:100px"><span></span>#{floats}<i style="position:absolute;width:10px;height:10px"></i></div>),
        %(<div style="position:relative;width:100px;direction:rtl"><div style="float:left;width:60px;height:5px"></div><div style="float:right;width:60px;height:30px"></div><i style="position:absolute;width:10px;height:10px"></i></div>)
      )
    end
  end

  describe 'tables' do
    def row(*cells, table: 'border-spacing:0')
      %(<table style="#{table}"><tr>#{cells.map {|css, content| %(<td style="#{css}">#{content}</td>) }.join}</tr></table>)
    end

    def block(height) = %(<div style="width:5px;height:#{height}px"></div>)

    # CSS 2.1 §17.5.3: "If a cell has no such line box or table-row, the baseline is the bottom of content edge of the cell
    # box" — of its content, its declared height aside.
    it 'aligns a cell without a line by where its content ends' do
      text = ['vertical-align:baseline;font-size:30px', 'Y']
      expect_layouts(
        row(['vertical-align:baseline', block(5)], text),
        row(['vertical-align:baseline', block(50)], text),
        row(['vertical-align:baseline;height:50px;padding:7px', block(5)], text),
        row(['vertical-align:baseline', block(50)], ['vertical-align:baseline', block(20)], ['', 'm']),
        row(['vertical-align:baseline', '<b style="float:left;width:5px;height:50px"></b>'], text),
        row(['vertical-align:baseline', '<div style="display:table"><div style="display:table-caption;height:16px">cap</div></div>'], text),
        # …none for one with nothing in it
        row(['vertical-align:baseline;padding:20px', ''], ['vertical-align:baseline;font-size:15px', 'Y']),
        row(['vertical-align:baseline;padding:20px', '<span></span>'], ['vertical-align:baseline;font-size:15px', 'Y']),
        # …and the table's own of its row's
        %(<div style="display:flex;align-items:baseline;font-size:30px">Y#{row(['vertical-align:baseline', block(5)], ['vertical-align:middle', block(50)], table: 'font-size:16px;border-spacing:0')}</div>)
      )
    end

    it 'sizes a column by a vertical cell\'s width, and aligns its content across it' do
      vertical = 'padding:0;font:16px monospace;writing-mode:vertical-lr;'
      expect_layouts(
        row([vertical + 'width:200px;max-width:90px', 'aa bb'], ['', 'x']),
        row([vertical + 'width:20px;min-width:90px', 'aa bb'], ['', 'x']),
        row([vertical + 'max-width:20px', 'aa bb'], ['', 'x']),
        row([vertical + 'height:200px;max-height:90px', 'aa bb'], ['', 'x']),
        row([vertical + 'width:60px;height:70px', 'aa bb'], ['', 'x']),
        row([vertical + 'width:60px;height:70px;vertical-align:bottom', 'aa bb'], ['', 'x']),
        row([vertical + 'width:60px;height:70px;vertical-align:baseline', 'aa bb'], ['', 'x']),
        row([vertical + 'width:50%;height:70px', 'aa bb'], ['', 'x']),
        row(['padding:0;writing-mode:vertical-rl;width:60px;height:70px', 'aa bb'], ['', 'x'])
      )
    end

    it 'gives a vertical cell the width of its column and the height of its row' do
      vertical = 'padding:0;font:16px monospace;writing-mode:vertical-rl;'
      table = ->(css, *rows) { %(<table style="border-spacing:0;#{css}">#{rows.map {|cells| "<tr>#{cells}</tr>" }.join}</table>) }
      cell = ->(css, content) { %(<td style="#{vertical}#{css}">#{content}</td>) }
      expect_layouts(
        # …whatever its `max-width`
        table['width:200px', cell['max-width:60px', 'aa']],
        table['', cell['max-width:60px', 'aa'], '<td style="padding:0;width:120px">x</td>'],
        table['', cell['max-width:20px', '<div style="width:40px">n</div>']],
        table['table-layout:fixed;width:200px', cell['max-width:60px', 'aa'] + '<td>x</td>'],
        table['table-layout:fixed;width:200px', cell['height:120px', 'n'] + '<td>x</td>'],
        table['table-layout:fixed;width:200px', cell['height:20px;width:30px', 'n'] + '<td>x</td>'],
        # …which its content fills
        table['font:16px monospace', cell['', '<div>a</div>'] + '<td>x<br>y</td>'],
        table['font:16px monospace', cell['height:24px', '<div style="height:100%">a</div>'] + '<td>x<br>y</td>']
      )
    end

    it 'has no margin of a percentage for a row, a group, a column or a cell' do
      expect_layouts(
        '<table><tr style="margin:5%"><td>a</td></tr></table>',
        '<table><tr style="margin:calc(5% + 1px)"><td>a</td></tr></table>',
        '<table><col style="margin:5%"><tr><td>a</td></tr></table>',
        '<table><tr><td style="padding:5px;margin:5%">a</td></tr></table>',
        '<table><tr style="margin:5px"><td>a</td></tr></table>',
        '<div style="display:table-row-group;padding:5%;margin:5%"></div>'
      )
    end
  end

  describe 'flex containers' do
    def column(css, *items) = %(<div style="display:flex;flex-flow:column;#{css}">#{items.join}</div>)

    # CSS Flexbox 1 §9.7: the scaled shrink factor is of the INNER flex base size.
    it 'shrinks a border-box item by its content size' do
      expect_layouts(
        '<div style="display:flex;width:100px"><div style="box-sizing:border-box;padding:0 10px;flex:0 1 80px"></div><div style="flex:0 1 80px"></div></div>',
        column('height:100px', '<div style="box-sizing:border-box;padding:10px 0;min-height:0;flex:0 1 80px"></div>', '<div style="flex:0 1 80px"></div>')
      )
    end

    it 'takes a percentage flex-basis of a vertical item of the room it has' do
      expect_layouts(
        column('width:200px;font:16px monospace', '<div style="flex:1;writing-mode:vertical-rl">aa bb cc</div>', '<div style="height:20px">x</div>'),
        column('width:200px;font:16px monospace', '<div style="flex:1 1 50%;writing-mode:vertical-rl;min-height:0">aa bb cc</div>')
      )
    end

    it 'holds an item of a ratio to the height its width makes' do
      expect_layouts(
        column('flex-wrap:wrap;width:300px;height:100px', '<div style="aspect-ratio:1;height:stretch;flex-basis:60px"></div>'),
        column('flex-wrap:wrap;width:300px;height:80px', '<div style="aspect-ratio:2;height:100px;flex-basis:60px"></div>'),
        # (…Chrome's: Firefox caps that minimum by a height that is a length)
        column('width:300px;height:80px', '<div style="aspect-ratio:1;height:stretch;min-height:min-content"></div>')
      )
    end

    # CSS Sizing 4 §4.3, the automatic minimum of a ratio's height.
    it 'makes a wrapping column of a ratio no shorter than its tallest item' do
      item = ->(css) { %(<div style="width:20px;#{css}"></div>) }
      expect_layouts(
        column('flex-wrap:wrap;aspect-ratio:1;width:20px', item['height:60px'], item['height:60px']),
        column('flex-wrap:wrap;aspect-ratio:1;width:20px', item['height:60px;flex-shrink:0'], item['height:40px']),
        column('flex-wrap:wrap;aspect-ratio:1;width:20px;min-height:0', item['height:60px'], item['height:60px']),
        # …though its lines break at the height of the ratio
        column('flex-wrap:wrap;aspect-ratio:1;width:20px', item['flex:0 0 60px'], '<div style="width:5px"></div>', '<div style="height:20px;width:7px"></div>')
      )
    end
  end
end
