import java.util.*;
public class P { public static void main(String[] a) {
  ListIterator<Character> it = Arrays.asList('a','b','c').listIterator();
  char x = it.next(); int ni = it.nextIndex(); char y = it.next();
  System.out.println("java " + x + " " + y + " | nextIndex after the first next(): " + ni + " | hasNext " + it.hasNext());
}}
