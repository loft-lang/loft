// C++: a free operator whose left parameter is a built-in.
#include <cstdio>
struct V2 { double x, y; };
V2 operator*(double k, V2 v) { return {k * v.x, k * v.y}; }
V2 operator-(double k, V2 v) { return {k - v.x, k - v.y}; }
int main() { V2 a{1, 2}; V2 b = 2.0 * a; V2 c = 10.0 - a; std::printf("%g %g %g %g\n", b.x, b.y, c.x, c.y); }
