e = "abc".each_char; a = e.next; pk = e.peek; b = e.next
f = StringIO.new("abc") rescue (require "stringio"; f = StringIO.new("abc")); f.getc
puts "ruby #{a} #{b} | peek #{pk} | pos #{f.pos}"
