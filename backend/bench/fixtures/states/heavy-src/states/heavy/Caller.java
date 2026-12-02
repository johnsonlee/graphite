package states.heavy;

/** Calls the method whose body exhausts the frontend's heap, and its neighbour, which is read as any other. */
public final class Caller {
    public static int run() {
        Heavy.heavy();
        return Heavy.light(1);
    }
}
