import java.util.Formattable;
public class Formatter implements Formattable {
  public void formatTo(java.util.Formatter f, int flags, int width, int precision) { f.format("flags=%d width=%d precision=%d", flags, width, precision); }
  public static void main(String[] a) { Formatter t = new Formatter(); System.out.println(String.format("[%s] [%-40.3s] [%#s]", t, t, t)); }
}
