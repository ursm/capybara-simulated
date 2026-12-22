# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# `<meta name=color-scheme>` (HTML §4.2.5.3; ext/csim_native/src/color_scheme.rs), which scheme each is shown in as
# Chrome 159 and Firefox 161 have it.
RSpec.describe '<meta name=color-scheme>' do
  let(:head) { '' }
  let(:session) {
    simulated_session(lambda {|_env|
      [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8>#{head}<p id=x>x"]]
    }).tap {|s| s.visit '/' }
  }

  # The scheme `element` is shown in: its `light-dark()`'s.
  def scheme(element = 'document.documentElement')
    session.evaluate_script(<<~JS)
      (() => {
        const e = #{element};
        e.style.outlineColor = 'light-dark(rgb(1, 1, 1), rgb(2, 2, 2))';
        return getComputedStyle(e).outlineColor === 'rgb(2, 2, 2)' ? 'dark' : 'light';
      })()
    JS
  end

  {
    'dark'                                                => 'dark',
    'only dark'                                           => 'dark',
    'DARK'                                                => 'dark',
    'light dark'                                          => 'light',
    'dark light'                                          => 'light',
    # (…a valid value the first is, whatever schemes it names)
    'normal"><meta name="color-scheme" content="dark'     => 'light',
    'purple"><meta name="color-scheme" content="dark'     => 'light',
    '"><meta name="color-scheme" content="dark'           => 'dark',
    'dark,"><meta name="color-scheme" content="dark'      => 'dark',
    'dark"><style>html { color-scheme: light }</style><i' => 'light',
    # (…a declared `normal` the page's too, and a list of no scheme there is the default one's: Chrome)
    'dark"><style>html { color-scheme: normal }</style><i' => 'dark',
    'dark"><style>html { color-scheme: purple }</style><i' => 'light'
  }.each do |content, shown|
    context "of #{content}" do
      let(:head) { %(<meta name="Color-Scheme" content="#{content}">) }

      it "shows the page #{shown}" do
        expect(scheme).to eq(shown)
      end
    end
  end

  context 'of dark' do
    let(:head) { '<meta id=m name=color-scheme content=dark>' }

    it 'is no declared `color-scheme`, nor what the user prefers' do
      expect(session.evaluate_script('getComputedStyle(document.documentElement).colorScheme')).to eq('normal')
      expect(session.evaluate_script("matchMedia('(prefers-color-scheme: dark)').matches")).to be(false)
      expect(session.evaluate_script("getComputedStyle(x).color === getComputedStyle(document.documentElement).color && getComputedStyle(x).color !== 'rgb(0, 0, 0)'")).to be(true)
    end

    it 'is what an element of no scheme of its own inherits' do
      expect(scheme('x')).to eq('dark')
      session.execute_script("x.style.colorScheme = 'light'")
      expect(scheme('x')).to eq('light')
    end

    it 'follows its meta: another value, another name, its removal and its return' do
      {
        "m.content = 'light'"            => 'light',
        "m.content = 'dark'"             => 'dark',
        "m.name = 'x'"                   => 'light',
        "m.name = 'color-scheme'"        => 'dark',
        "m.removeAttribute('content')"   => 'light',
        "m.setAttribute('content', 'dark'), window.kept = m, m.remove()" => 'light',
        "x.append(kept)"                 => 'dark',
        "document.head.append(Object.assign(document.createElement('meta'), {name: 'color-scheme', content: 'light'}))" => 'light'
      }.each do |step, shown|
        session.execute_script(step)
        expect(scheme).to eq(shown), step
      end
    end

    it 'is not the next page\'s' do
      expect(scheme).to eq('dark')
      session.execute_script("document.open(); document.write('<!doctype html><p id=x>x'); document.close()")
      expect(scheme).to eq('light')
    end
  end
end
