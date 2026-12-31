# frozen_string_literal: true

module Capybara
  module Simulated
    # What is kept of a process's work by the content it was made of — bytecode, decoded pixels — up to `limit` bytes, the
    # least recently used going first. Of the last one stored it keeps whatever its size, which is about to be used. Its
    # caller locks it.
    class BytesLru
      # (…what an entry weighs beside its value's bytes, so that ones of next to none are not without number)
      ENTRY_BYTES = 1024

      attr_reader :bytes

      def initialize(limit)
        @limit   = limit
        @bytes   = 0
        @entries = {}
      end

      def key?(key) = @entries.key?(key)
      def size      = @entries.size

      # (…a Hash is in the order its keys came: one used is put last)
      def [](key)
        entry = @entries.delete(key)
        return unless entry

        @entries[key] = entry
        entry.first
      end

      def store(key, value, bytes)
        delete key
        @entries[key] = [value, bytes + ENTRY_BYTES]
        @bytes += bytes + ENTRY_BYTES
        delete @entries.first.first while @bytes > @limit && @entries.size > 1
        value
      end

      def delete(key)
        value, bytes = @entries.delete(key)
        @bytes -= bytes if bytes
        value
      end
    end
  end
end
