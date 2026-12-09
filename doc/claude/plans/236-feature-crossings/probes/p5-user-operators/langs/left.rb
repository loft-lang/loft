# Ruby: Float#* asks the right operand to `coerce`, which reorders the pair.
class V2
  attr_reader :x, :y
  def initialize(x, y) = (@x, @y = x, y)
  def *(k) = V2.new(@x * k, @y * k)
  def coerce(k) = [Scalar.new(k), self]
end
class Scalar
  def initialize(k) = (@k = k)
  def *(v) = V2.new(@k * v.x, @k * v.y)
  def -(v) = V2.new(@k - v.x, @k - v.y)
end
a = V2.new(1.0, 2.0); b = 2.0 * a; c = 10.0 - a
puts "#{'%g' % b.x} #{'%g' % b.y} #{'%g' % c.x} #{'%g' % c.y}"
