# Dev helper: regenerate spec/support/idl_known_gaps.yml from a live probe of
# the VM, listing exactly the IDL members currently absent (deduped, sorted).
# Run after implementing members so the symmetric coverage gate stays honest.
#
#   bundle exec ruby script/regen_idl_gaps.rb
#
# The probes are the gate's own (IdlCoverage, spec/support/idl_coverage.rb), so the two cannot measure different
# things. The file's hand-written COMMENTS are kept: its header as it stands, and every comment block above an
# interface or a member, which goes with that entry — wherever sorting moves it — for as long as the entry is a gap.
# A block whose entry is no gap any more goes with it, and is named on stderr, in case it said something that still
# holds of another. A block belongs to the ONE line under it: a note about a run of members sits above the first and
# goes when that one does (so give each member it is about its own), and one above the first interface is the header's.
require 'capybara/simulated'
require_relative '../spec/support/idl_coverage'

HEADER = <<~H
  # Known WebIDL existence gaps — members declared in the spec surface
  # (spec/support/idl_members.json) that the driver does not yet expose.
  #
  # The idl_coverage_spec gate is symmetric: a gap not listed here turns the
  # suite RED (implement it or add it here), and an entry here that is now
  # present ALSO turns it RED (delete the stale line). Shrinking this file is
  # the spec-compliance backlog made measurable. Regenerate after implementing
  # members with: bundle exec ruby script/regen_idl_gaps.rb
H

# The comments of the file at `path`: [header, {interface => block}, {[interface, member] => block}], a block its
# lines as written. The file is the shape this script writes — a header, then `Interface:` keys each over `  - member`
# lines — and anything else in it is refused rather than dropped.
def read_comments(path)
  return [HEADER, {}, {}] unless File.exist?(path)
  header    = nil
  by_iface  = {}
  by_member = {}
  pending   = +''
  iface     = nil
  File.foreach(path).with_index(1) do |line, lineno|
    case line
    when /\A\s*(#.*)?$/
      pending << line
    when /\A(\w+):\s*$/
      # (…what comes before the first interface the header, all of it)
      if header.nil?
        header = pending
      elsif !pending.empty?
        by_iface[$1] = pending
      end
      iface   = $1
      pending = +''
    when /\A  - (\w+)\s*$/
      raise "#{path}:#{lineno}: a member before any interface" unless iface
      by_member[[iface, $1]] = pending unless pending.empty?
      pending = +''
    else
      raise "#{path}:#{lineno}: not a line this script writes: #{line.inspect}"
    end
  end
  # (…a file of no entry all header — what this script writes once every gap is gone — and blank lines after the last
  # entry nothing)
  return [pending, {}, {}] if header.nil?
  raise "#{path}: a comment after the last entry" if pending.match?(/^\s*#/)
  [header, by_iface, by_member]
end

app = ->(_e) { [200, {'content-type' => 'text/html'}, ['<!doctype html><html><body></body></html>']] }
session = Capybara::Session.new(:simulated, app)
session.visit '/'

gaps = IdlCoverage::PROBES.keys.sort.each_with_object({}) {|iface, h|
  next unless IdlCoverage::SURFACE[iface]
  missing = IdlCoverage.missing(session, iface).sort
  h[iface] = missing unless missing.empty?
}

header, iface_notes, member_notes = read_comments(IdlCoverage::GAPS_PATH)
body = gaps.map {|iface, members|
  iface_notes.delete(iface).to_s + "#{iface}:\n" + members.map {|m| member_notes.delete([iface, m]).to_s + "  - #{m}\n" }.join
}.join
File.write(IdlCoverage::GAPS_PATH, header + body)

iface_notes.each {|iface, block| warn "dropped the comment above #{iface}, no gap now:\n#{block}" }
member_notes.each {|(iface, m), block| warn "dropped the comment above #{iface}.#{m}, no gap now:\n#{block}" }
puts "wrote allowlist: #{gaps.size} interfaces, #{gaps.values.sum(&:size)} members"
