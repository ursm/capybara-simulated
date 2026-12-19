# frozen_string_literal: true

# Vendors the fonts the specs are laid out in (spec/fonts/, named by spec/fonts/fonts.conf) from a directory holding
# the upstream releases — a distribution's /usr/share/fonts, searched by file name:
#
#   ruby script/vendor_spec_fonts.rb [/usr/share/fonts]
#
# The Liberation faces go in as released: "Liberation" is a name the Open Font License reserves to the original. The
# Noto ones, which reserve none, are subset (harfbuzz's `hb-subset`) to the characters specs are written in; a spec
# that needs another adds it here — a script's face with the ASCII its release has, a combining mark being set in one
# face with the character it is on. A subset keeps its glyphs' advances, the face's vertical metrics and every
# feature, so it measures as its release does.
require 'fileutils'
require 'tmpdir'

SOURCE  = ARGV.fetch(0, '/usr/share/fonts')
TARGET  = File.expand_path('../spec/fonts', __dir__)
STYLES  = %w[Regular Bold Italic BoldItalic].freeze
LATIN   = 'U+0020-007E,U+00A0-017F,U+0370-03FF,U+0400-045F,U+1E9E,U+2000-209F,U+20AC,U+2122,U+2150-215F,U+2190-2193,U+2212,U+FB01-FB02,U+FFFD'
SUBSETS = {
  'NotoSans-Regular.ttf'           => LATIN,
  'NotoSans-Bold.ttf'              => LATIN,
  'NotoSansMono-Regular.ttf'       => LATIN,
  'NotoSansMono-Bold.ttf'          => LATIN,
  'NotoSerif-Regular.ttf'          => LATIN,
  'NotoSerif-Medium.ttf'           => LATIN,
  'NotoSerif-Bold.ttf'             => LATIN,
  'NotoSerif-SemiCondensed.ttf'    => LATIN,
  'NotoSerif-Condensed.ttf'        => LATIN,
  'NotoSerif-CondensedBold.ttf'    => LATIN,
  'NotoSerif-ExtraCondensed.ttf'   => LATIN,
  'NotoSansArabic-Regular.ttf'     => 'U+0020-007E,U+0600-06FF',
  'NotoSansDevanagari-Regular.ttf' => 'U+0020-007E,U+0903,U+093E',
  'NotoSansKhmer-Regular.ttf'      => 'U+0020-007E,U+17BB',
  'NotoSansMath-Regular.ttf'       => 'U+0020-007E,𝔘𝔫𝟘𝟙',
  'NotoSansOgham-Regular.ttf'      => 'U+0020-007E,U+1680-169C',
  'NotoSansSymbols-Regular.ttf'    => 'U+0020-007E,U+2160-218B,U+2460-24FF,U+2600-26FF',
  'NotoSansThai-Regular.ttf'       => 'U+0020-007E,U+0E00-0E5B',
  'NotoColorEmoji.ttf'             => " #*0123456789\u{200D}\u{20E3}\u{FE0F}⚓❤🇯🇵🎶🏁🏻🏼🏽🏾🏿👈👉👋👍👦👧👨👩💻😀😁😺🤓"
}.freeze
CJK     = 'U+0020-007E,U+3000-30FF,U+FF01-FF5E,' \
          '一三二京人信像加名大天字学庁必折文日本東気漢生画白直私空章良要語返追送都長食진희'

def upstream(name)
  Dir.glob("**/#{name}", base: SOURCE).first&.then { File.join(SOURCE, _1) } or abort "#{name} is not under #{SOURCE}"
end

def subset(name, characters, index: 0, to: File.join(TARGET, name))
  ranges, text = characters.split(',').partition { _1.start_with?('U+') }
  unicodes     = ranges + text.join.each_char.map { format('U+%04X', _1.ord) }
  command      = ['hb-subset', upstream(name), "--face-index=#{index}", "--unicodes=#{unicodes.join(',')}", '--layout-features=*', '--name-IDs=*', "--output-file=#{to}"]
  system(*command, exception: true)
end

# The faces of `paths` in one font collection: each one's table directory behind the collection's header, its offsets
# moved to where the face now begins.
def collection(paths, to)
  fonts  = paths.map { File.binread(_1) }
  header = ['ttcf', 1, 0, fonts.size].pack('a4nnN').bytesize + (4 * fonts.size)
  starts = fonts.each_index.map {|i| header + fonts.first(i).sum(&:bytesize) }
  moved  = fonts.zip(starts).map {|font, start|
    font.dup.tap do |face|
      face[4, 2].unpack1('n').times do |table|
        at          = 12 + (16 * table) + 8
        face[at, 4] = [face[at, 4].unpack1('N') + start].pack('N')
      end
    end
  }
  File.binwrite to, ['ttcf', 1, 0, fonts.size, *starts].pack('a4nnNN*') + moved.join
end

FileUtils.mkdir_p TARGET
%w[Sans Serif Mono].product(STYLES) do |family, style|
  name = "Liberation#{family}-#{style}.ttf"
  FileUtils.install upstream(name), File.join(TARGET, name), mode: 0o644
end

SUBSETS.each {|name, characters| subset name, characters }

# (…the Japanese and the Simplified Chinese face of the release's collection: a face at an index of its own, and one
# character drawn two ways)
Dir.mktmpdir do |dir|
  faces = [0, 2].map {|index| File.join(dir, "#{index}.otf").tap { subset 'NotoSansCJK-Regular.ttc', CJK, index:, to: _1 } }
  collection faces, File.join(TARGET, 'NotoSansCJK-Regular.ttc')
end
