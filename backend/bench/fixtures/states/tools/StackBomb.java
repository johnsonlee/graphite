import java.nio.file.Files;
import java.nio.file.Path;
import org.objectweb.asm.ClassWriter;
import org.objectweb.asm.Label;
import org.objectweb.asm.MethodVisitor;
import org.objectweb.asm.Opcodes;

/**
 * Writes states/heavy/Heavy.class: `light(int)`, and `heavy()`, which holds DEPTH values on the operand stack across
 * BRANCHES jumps. The class is valid, and under 64 KB of code; converting `heavy` keeps a copy of the operand stack
 * for every jump, DEPTH x BRANCHES references, which is what runs the frontend out of a small heap inside this one body.
 */
public final class StackBomb {
    public static void main(String[] args) throws Exception {
        Path out = Path.of(args[0]);
        int depth = Integer.parseInt(args[1]), branches = Integer.parseInt(args[2]);
        ClassWriter writer = new ClassWriter(0);
        writer.visit(Opcodes.V1_6, Opcodes.ACC_PUBLIC | Opcodes.ACC_FINAL, "states/heavy/Heavy", null, "java/lang/Object", null);
        MethodVisitor light = writer.visitMethod(Opcodes.ACC_PUBLIC | Opcodes.ACC_STATIC, "light", "(I)I", null, null);
        light.visitCode();
        light.visitVarInsn(Opcodes.ILOAD, 0);
        light.visitInsn(Opcodes.ICONST_1);
        light.visitInsn(Opcodes.IADD);
        light.visitInsn(Opcodes.IRETURN);
        light.visitMaxs(2, 1);
        light.visitEnd();
        MethodVisitor heavy = writer.visitMethod(Opcodes.ACC_PUBLIC | Opcodes.ACC_STATIC, "heavy", "()V", null, null);
        heavy.visitCode();
        for (int value = 0; value < depth; value++) {
            heavy.visitInsn(Opcodes.ICONST_0);
        }
        for (int branch = 0; branch < branches; branch++) {
            Label next = new Label();
            heavy.visitJumpInsn(Opcodes.GOTO, next);
            heavy.visitLabel(next);
        }
        heavy.visitInsn(Opcodes.RETURN);
        heavy.visitMaxs(depth, 0);
        heavy.visitEnd();
        writer.visitEnd();
        Path file = out.resolve("states/heavy/Heavy.class");
        Files.createDirectories(file.getParent());
        Files.write(file, writer.toByteArray());
    }
}
