package wiring.app;

import org.springframework.context.annotation.Primary;
import org.springframework.stereotype.Repository;

/** One of two stores, and the one a container prefers. */
@Repository
@Primary
public class FastStore implements Store {
    public String read(String key) {
        return "fast:" + key;
    }
}
