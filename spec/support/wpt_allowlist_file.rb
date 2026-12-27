# frozen_string_literal: true

require 'yaml'

# One of the WPT gate's allowlists (wpt_expected_failures.yml, wpt_out_of_scope.yml) as text: a header of comments, then an
# entry for each test file, by name, with the comment written above it. What is written by hand there — the header, a comment,
# how an entry is wrapped — is the file's own, and an update leaves it as it is: only an entry whose content changed is
# written anew, as Psych has it, under the comment it had.
class WptAllowlistFile
  Entry = Struct.new(:comment, :text, :content)

  def initialize(source)
    @header, body = source.match(/\A(.*?^---\n)(.*)\z/m)&.captures || raise(ArgumentError, 'no `---` line under a header')

    # (…an entry starts at a line's start, where a list's items, a long key's `:` and the comment above the next one are too)
    chunks = body.lines.slice_before(/\A[^\s:#-]/).to_a
    chunks.unshift [] unless chunks.first&.first&.start_with?('#')
    comments = chunks.map {|lines| lines.pop(lines.reverse.take_while { |line| line.start_with?('#') }.size).join }

    @tail    = comments.pop
    @entries = chunks.drop(1).zip(comments).to_h {|lines, comment|
      text         = lines.join
      rel, content = YAML.safe_load(text).first
      [rel, Entry.new(comment, text, content)]
    }
  end

  # The file with `contents` (test file => what is recorded of it) in it.
  def update(contents)
    entries = contents.sort.map {|rel, content|
      entry = @entries[rel]
      entry && same?(entry.content, content) ? entry.comment + entry.text : "#{entry&.comment}#{{rel => content}.to_yaml.delete_prefix("---\n")}"
    }
    [@header, *entries, @tail].join
  end

  # The test files with a comment that `contents` has nothing of: what an update drops with them.
  def noted_without(contents)
    @entries.filter_map {|rel, entry| rel unless entry.comment.empty? || contents.key?(rel) }
  end

  private

  # (…a list the same in any order)
  def same?(a, b)
    a == b || (a.is_a?(Array) && b.is_a?(Array) && a.tally == b.tally)
  end
end
