package states.app;

/** The build script replaces `iload_0` of run by `nop`, so the body's stack underflows. */
final class Broken {
    private Broken() {}

    static int run(int x) {
        return x + 12345;
    }
}
