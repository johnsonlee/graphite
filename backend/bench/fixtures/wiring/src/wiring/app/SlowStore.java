package wiring.app;

import org.springframework.stereotype.Repository;

@Repository
public class SlowStore implements Store {
    public String read(String key) {
        return "slow:" + key;
    }
}
