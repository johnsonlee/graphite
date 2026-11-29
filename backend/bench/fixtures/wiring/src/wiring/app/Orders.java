package wiring.app;

import org.springframework.stereotype.Service;

/** One constructor and no annotation on it: a container injects it all the same. */
@Service
public class Orders {
    private final Store store;
    private final Audit audit;

    public Orders(Store store, Audit audit) {
        this.store = store;
        this.audit = audit;
    }

    public String find(String id) {
        audit.record("find:" + id);
        return store.read(id);
    }
}
