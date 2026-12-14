public class Fallback { public static void main(String[] a) { Integer n = null; System.out.println("n=" + java.util.Objects.toString(n, "-") + " n=" + n); } }
