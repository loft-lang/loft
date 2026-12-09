#include <iostream>
#include <iterator>
#include <string>
#include <sstream>
int main() {
  std::string s = "abc"; auto it = s.begin();
  auto n = std::next(it);            // a copy one further on; `it` does not move
  char at_it = *it, at_n = *n; ++it; // `++it` is the step
  std::istringstream f("abc"); f.get();
  std::cout << "c++ std::next(it) " << at_n << " leaves *it " << at_it << " | ++it -> " << *it << " | tellg " << f.tellg() << "\n";
}
