require 'capybara/simulated'
require_relative 'support/session_teardown'

# Two quirks of layout in quirks mode: HTML §15.3.9's "margin collapsing quirks", and Quirks Mode §3.4's "blocks ignore
# line-height quirk", which limited-quirks mode has too. Chrome 159's and Firefox 162's figures, measured in the fonts of
# spec/fonts.
RSpec.describe 'the layout of a page in quirks mode' do
  limited = '<!DOCTYPE html PUBLIC "-//W3C//DTD XHTML 1.0 Transitional//EN" "http://www.w3.org/TR/xhtml1/DTD/xhtml1-transitional.dtd">'

  let(:doctype) { '' }

  def visit(body)
    html = "#{doctype}<meta charset=utf-8><style>body { margin: 0; font: 16px/20px monospace } table { font: inherit; border-spacing: 0 } td, th { padding: 0 } p { width: 50px }</style><body>#{body}"
    simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|s| s.visit '/' }
  end

  def tops(body, *ids, after: '')
    visit(body).evaluate_script("(() => { #{after}; return #{ids.to_json}.map((id) => document.getElementById(id).getBoundingClientRect().top) })()")
  end

  def height(body, id = 'd')
    visit(body).evaluate_script("document.getElementById('#{id}').getBoundingClientRect().height")
  end

  describe 'the margins of a body or a cell' do
    it 'takes its first child\'s above it, and a last paragraph\'s in a cell below it' do
      expect(tops('<p id=a>x</p><p id=b>x</p>', 'a', 'b')).to eq([0, 36])
      expect(tops('<ul id=a><li>x</ul><!-- --><p id=b>x</p>', 'a', 'b')).to eq([0, 36])
      expect(height('<table><td id=d><p>x</table>')).to eq(20)
      expect(height('<table><th id=d><!-- --> <p>x</p><p>y</table>')).to eq(56)
      expect(height('<table><td id=d><ul><li>x</ul></table>')).to eq(36)
    end

    it 'leaves one that text, an element or an author\'s rule comes before, and one in another box' do
      expect(tops('t<p id=a>x</p>', 'a')).to eq([36])
      expect(tops('<i hidden>t</i><p id=a>x</p>', 'a')).to eq([16])
      expect(height('<table><td id=d><p style="margin: 16px">x</table>')).to eq(52)
      expect(height('<table><td id=d><div><p>x</div></table>')).to eq(52)
      expect(height('<div id=d style="display: table-cell"><p>x</div>')).to eq(52)
    end

    it 'goes by what a script made of the children' do
      expect(tops('<p id=a>x</p>', 'a', after: "document.body.prepend(document.createElement('i'))")).to eq([16])
      expect(tops('<i id=i></i><p id=a>x</p>', 'a', after: 'a.getBoundingClientRect(); i.remove()')).to eq([0])
      expect(tops('<p id=a>x</p>', 'a', after: "a.getBoundingClientRect(); document.body.prepend('t')")).to eq([36])
      expect(tops(' <p id=a>x</p>', 'a', after: "a.getBoundingClientRect(); document.body.firstChild.data = 't'")).to eq([36])
      expect(tops('t<p id=a>x</p>', 'a', after: "a.getBoundingClientRect(); document.body.firstChild.data = ' '")).to eq([0])
    end

    context 'in limited-quirks mode' do
      let(:doctype) { limited }

      it 'leaves them all' do
        expect(height('<table><td id=d><p>x</table>')).to eq(52)
      end
    end
  end

  ['', limited].each do |mode|
    describe "a line #{mode.empty? ? 'in quirks mode' : 'in limited-quirks mode'}" do
      let(:doctype) { mode }

      image = '<i style="display: inline-block; width: 50px; height: 5px"></i>'

      {
        'an image alone'                                => [image, 5],
        'an image amid white space'                     => [" #{image} ", 5],
        'two lines of them'                             => ["#{image}<br>#{image}", 10],
        'an image in an inline box'                     => ["<span>#{image}</span>", 5],
        'an inline box that has room of its own'        => ["<span style='padding-left: 5px'>#{image}</span>", 20],
        'text beside it'                                => ["#{image}x", 20],
        'text alone in an inline box of a smaller line' => ['<span style="font-size: 5px; line-height: 6px">x</span>', 6],
        'a line break alone'                            => ['<br>', 20],
        'a line break in such a box'                    => ['<span style="font-size: 5px; line-height: 6px"><br></span>', 6],
        'a line break after an image'                   => ["#{image}<br>", 5],
        'a line of its own amid them'                   => ["#{image}<br><br>#{image}", 30],
        'a list item, whatever its marker'              => ["<li style='list-style: none'>#{image}</li>", 20]
      }.each do |what, (content, tall)|
        it "is as tall as what is on it: #{what}" do
          expect(height("<div id=d>#{content}</div>")).to eq(tall)
        end
      end
    end
  end

  context 'in no-quirks mode' do
    let(:doctype) { '<!DOCTYPE html>' }

    it 'has neither' do
      expect(height('<table><td id=d><p>x</table>')).to eq(52)
      expect(tops('<p id=a>x</p>', 'a')).to eq([16])
      expect(height('<div id=d><i style="display: inline-block; width: 50px; height: 5px"></i></div>')).to eq(20)
    end
  end
end
