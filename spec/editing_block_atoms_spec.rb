# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/editing_notation'

# An image laid out as a block — every image of a page whose stylesheet has `img { display: block }` — is a line of its own to
# the caret of an editing host (caret.rs `Walk`): a step from the line beside it stops on its near side, and a Backspace or a
# Delete from that line leaves it (editing_delete.rs `beside_atom`). The execCommand draft's `delete` and `forwardDelete`
# remove an `<img>` next to the place whatever its `display`. Every expectation is Chrome 159's and Firefox 162's,
# 2026-12-25, but where it says.
RSpec.describe 'an image laid out as a block in an editing host' do
  include EditingNotation

  let(:session) {
    page = EditingNotation.page(style: 'img,canvas,input{display:block;width:50px;height:20px}')
    simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] }).tap {|s| s.visit '/' }
  }

  def expect_keys(*keys, cases)
    expect(cases.keys.to_h {|markup| [markup, after_keys(session, markup, *keys)] }).to eq(cases)
  end

  it 'is stopped at on either side by a caret from the line beside it' do
    expect_keys(
      :left,
      '<img>[]line'                                     => '<img>|line',
      '<p>ab</p><p><img>[]line</p>'                     => '<p>ab</p><p><img>|line</p>',
      '<p>ab</p><img><p>[]line</p>'                     => '<p>ab</p><img>|<p>line</p>',
      "<div>abc</div>\n<img>\n<br>\n<div>[]line</div>" => "<div>abc</div>\n<img>\n|<br>\n<div>line</div>"
    )
    expect_keys(:left, :left, '<p>ab</p><p><img></p><p>[]line</p>' => '<p>ab</p><p>|<img></p><p>line</p>')
    expect_keys(
      :right,
      'ab[]<img>line'               => 'ab|<img>line',
      '<p>ab[]</p><img><p>line</p>' => '<p>ab</p>|<img><p>line</p>'
    )
    expect_keys(
      :right,
      :right,
      'ab[]<img>line'               => 'ab<img>|line',
      '<p>ab[]</p><img><p>line</p>' => '<p>ab</p><img>|<p>line</p>'
    )
  end

  it 'has what is typed beside it on its own line' do
    expect_keys(
      :right,
      'x',
      '<p>ab[]</p><img><p>line</p>'        => '<p>ab</p>x^<img><p>line</p>',
      '<p>ab[]</p><p><img></p><p>line</p>' => '<p>ab</p><p>x^<img></p><p>line</p>'
    )
    expect_keys(:right, :right, 'x', '<p>ab[]</p><img><p>line</p>' => '<p>ab</p><img>x^<p>line</p>')
  end

  it 'stays as a line beside it is deleted from' do
    expect_keys(
      :backspace,
      '<img>[]line'                   => '<img>^line',
      'abc<img>[]line'                => 'abc<img>^line',
      '<input>[]line'                 => '<input>^line',
      '<img><br><p>[]line</p>'        => '<img><p>^line</p>',
      '<p>abc</p><img>{}<br><p>x</p>' => '<p>abc</p><img>|<p>x</p>',
      # (…the line joined beside it: Chrome and the draft, where Firefox deletes the line)
      '<p>abc</p><img><p>[]line</p>'  => '<p>abc</p><img>^line',
      '<p>abc</p><img>{}<p>line</p>'  => '<p>abc</p><img>^line',
      '<img>{}<b>line</b>'            => '<img>|<b>line</b>',
      '<div style="display:flex"><img>{}<br></div>' => '<div style="display:flex"><img>|</div>'
    )
    # (…nothing back from before another, or a table: both)
    expect_keys(
      :backspace,
      '<p>abc</p><img>{}<img><p>line</p>'                 => '<p>abc</p><img>|<img><p>line</p>',
      '<img>{}<table><tbody><tr><td>b</td></tr></tbody></table>' => '<img>|<table><tbody><tr><td>b</td></tr></tbody></table>'
    )
    expect_keys(
      :delete,
      'abc[]<img>line'               => 'abc^<img>line',
      # (…the caret where it was: Chrome, Firefox's after the paragraph)
      '<p>abc[]</p><img><p>line</p>' => '<p>abc^</p><img><p>line</p>'
    )
  end

  it 'keeps the empty block after it, which nothing on its own line is joined with' do
    expect_keys(:delete, '<p>a</p><img>{}<p><br></p>' => '<p>a</p><img>|<p><br></p>', '<p>a</p><hr>{}<p><br></p>' => '<p>a</p><hr>|<p><br></p>')
  end

  # (…Firefox's Backspace leaves an `<hr>`, where the caret goes after it)
  it 'is unlike a rule, taken from the line beside it, and a canvas, whose neighbours are joined across it' do
    expect_keys(:backspace, '<hr>[]line' => '^line', '<p>abc</p><hr><p>[]line</p>' => '<p>abc</p><p>^line</p>')
    expect_keys(
      :delete,
      '<p>abc</p>{}<hr><p>line</p>'              => '<p>abc</p><p>^line</p>',
      '<p>abc[]</p><canvas></canvas><p>line</p>' => '<p>abc^line</p>'
    )
  end
end
