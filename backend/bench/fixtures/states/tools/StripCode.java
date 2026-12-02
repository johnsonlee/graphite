import java.nio.file.Files;
import java.nio.file.Path;
import org.objectweb.asm.ClassReader;
import org.objectweb.asm.ClassWriter;

/** Rewrites a class file without any method's Code attribute: methods that are neither abstract nor native, and have no body. */
public final class StripCode {
    public static void main(String[] args) throws Exception {
        Path file = Path.of(args[0]);
        ClassWriter writer = new ClassWriter(0);
        new ClassReader(Files.readAllBytes(file)).accept(writer, ClassReader.SKIP_CODE);
        Files.write(file, writer.toByteArray());
    }
}
