# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A text field is scrolled to its caret as a user types in it or moves the caret (scroll_into_view.rs `reveal_carets`), as
# little as shows it, and by a script's `scrollLeft`; a click is at the text it shows there. Chrome 159 and Firefox 162
# within a pixel of each other (Chrome rounds down, Firefox to the nearest), 2026-12-25.
RSpec.describe "a text field's scroll" do
  def field(markup)
    page = "<!DOCTYPE html><meta charset=utf-8><style>#f{font:16px/20px 'Liberation Sans';width:100px;height:20px;border:0;padding:0}</style>#{markup}"
    simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] }).tap {|s| s.visit '/' }
  end

  def after(session, *keys)
    session.driver.send_keys(*keys)
    session.evaluate_script('[f.selectionStart, Math.round(f.scrollLeft)]')
  end

  it 'follows the caret as it is typed in and moved' do
    s = field('<input id=f>')
    s.execute_script('f.focus()')
    expect(after(s, 'abcdefghijklm')).to eq([13, 0])
    expect(after(s, 'nopqrstuvwxyz')).to match([26, be_within(1).of(103)])
    expect(after(s, :home)).to eq([0, 0])
    expect(after(s, :end)).to match([26, be_within(1).of(103)])
    expect(after(s, *[:left] * 10)).to match([16, be_within(1).of(103)])
  end

  it 'shows a caret scrolled out of it, some of the text before it with it, as a key moves that' do
    s = field("<input id=f value='#{'abcdefghij' * 10}'>")
    s.execute_script('f.focus(); f.setSelectionRange(20, 20); f.scrollLeft = 640')
    expect(after(s, :left)).to match([19, be_within(1).of(142)])
  end

  it 'is what a script sets, and where a click is at' do
    s = field("<input id=f value='#{'abcdefghij' * 10}'>")
    expect(s.evaluate_script('[f.scrollLeft = 200, f.scrollLeft, (f.scrollLeft = 99999, f.scrollLeft === f.scrollWidth - f.clientWidth)]')).to eq([200, 200, true])
    s.execute_script('f.scrollLeft = 200')
    s.find('#f').click
    expect(s.evaluate_script('[f.selectionStart, f.scrollLeft]')).to eq([34, 200])
  end

  # (…the spaces at the text's end go on from it to the left, those at its start from the right edge)
  it "puts a click in the spaces at either end of a right-to-left field's text" do
    s = field("<input id=f dir=rtl value='  abc  '>")
    places = [30, 92, 96, 99].map {|x|
      s.find('#f').click(x: x, y: 10, offset: :top_left)
      s.evaluate_script('f.selectionStart')
    }
    expect(places).to eq([7, 2, 1, 0])
  end
end
