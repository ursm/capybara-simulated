# frozen_string_literal: true

require 'open3'
require 'rbconfig'

# CSS text nested as deep as a page writes it. The specs set no limit — css-values-4 has a UA take "at least 32 levels
# of nesting" of a calculation, and css-syntax says nothing; Firefox stops at 75 blocks of any kind, one inside the
# other, and so does the parser here (cssparser's `TooManyNestedBlocks`). Chrome stops at 100 levels of a `calc()`,
# and at none of the rest: it takes 20,000 parentheses of a condition, and 5,000 nested rules, or 20,000 levels of a
# selector, of an `@media` or of a `var()`, end its renderer. What is nested deeper is invalid, as anything the parser
# does not know is.
#
# In a process of its own, and there on a Fiber's stack — 512 KB, what Capybara's lazy results are filtered on: one that
# ends takes its example with it, not the suite.
RSpec.describe 'Deeply nested CSS text' do
  # What each of `asks` — an expression in which `nest(open, inner, close)` is `inner` in `depth` of them — comes to.
  def nested(depth, asks)
    script = <<~RUBY
      require 'capybara/simulated'
      page = <<~'HTML'
        <!doctype html><meta charset=utf-8><div id=t></div><script>
          const nest = (open, inner, close) => open.repeat(#{depth}) + inner + close.repeat(#{depth});
          // (…of the color the sheet \\`css\\` gives \\`t\\`)
          function colored(css) {
            const style = document.createElement('style');
            style.textContent = css;
            document.head.append(style);
            const {color} = getComputedStyle(t);
            style.remove();
            return color === 'rgb(1, 2, 3)';
          }
          function wide(css) {
            t.style.width = '';
            t.style.width = css;
            return getComputedStyle(t).width === '77px';
          }
          const asked = ask => { try { return ask() } catch (e) { return e.name } };
        </script>
      HTML
      s = Capybara::Session.new(:simulated, ->(_env) { [200, {'content-type' => 'text/html'}, [page]] })
      s.visit '/'
      Fiber.new { p s.evaluate_script(#{"[#{asks.map {|ask| "asked(() => #{ask})" }.join(', ')}]".inspect}) }.resume
    RUBY
    out, status = Open3.capture2e(RbConfig.ruby, '-rbundler/setup', '-Ilib', '-e', script, chdir: File.expand_path('..', __dir__))
    raise "the process ended (#{status}): #{out.lines.first(3).join}" unless status.success?

    asks.zip(eval(out.lines.last)).to_h
  end

  taken = {
    "colored(nest(':is(', '#t', ')') + '{color: rgb(1, 2, 3)}')"                    => false,
    "colored(nest('@media all{', '#t{color: rgb(1, 2, 3)}', '}'))"                  => false,
    "colored('#t{' + nest('&{', 'color: rgb(1, 2, 3)', '}') + '}')"                 => false,
    "colored('@media ' + nest('(', 'width', ')') + '{#t{color: rgb(1, 2, 3)}}')"    => false,
    "colored('@supports ' + nest('(', 'top:0', ')') + '{#t{color: rgb(1, 2, 3)}}')" => false,
    "wide(nest('calc(', '77px', ')'))"                                              => false,
    "wide('calc(' + nest('(', '77px', ')') + ')')"                                  => false,
    "wide(nest('var(--none,', '77px', ')'))"                                        => false,
    "CSS.supports('width', nest('calc(', '1px', ')'))"                              => false,
    "CSS.supports(nest('(', 'top:0', ')'))"                                         => false,
    "matchMedia(nest('(', 'width', ')')).matches"                                   => false,
    "document.querySelectorAll(nest(':is(', '#t', ')')).length === 1"               => 'SyntaxError',
    "t.matches(nest(':is(', '#t', ')'))"                                            => 'SyntaxError'
  }

  it 'is taken to the depth Firefox takes' do
    expect(nested(70, taken.keys)).to eq(taken.transform_values { true })
  end

  it 'is invalid past it' do
    expect(nested(80, taken.keys)).to eq(taken)
  end

  it 'is invalid however deep' do
    expect(nested(20_000, taken.keys)).to eq(taken)
  end

  # Parentheses too deep cost the declaration, the rule or the source size they are in. (…braces too deep cost the rule
  # after them as well, in Firefox and here, though not in Chrome: the block refused is not read to its end)
  it 'leaves the rest of the page as it is' do
    asks = [
      "colored('#t{width: ' + nest('calc(', '1px', ')') + '; color: rgb(1, 2, 3)}')",
      "colored(nest(':is(', '#t', ')') + '{color: red} #t{color: rgb(1, 2, 3)}')",
      "((t.innerHTML = `<img sizes=\"${nest('calc(', '77px', ')')}\" srcset=\"data:, 100w\">`), t.firstChild.sizes.length > 0)"
    ]
    expect(nested(20_000, asks)).to eq(asks.to_h {|ask| [ask, true] })
  end
end
