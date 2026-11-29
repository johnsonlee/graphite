package wiring.app;

import jakarta.inject.Inject;
import java.util.concurrent.Executor;
import org.springframework.beans.factory.annotation.Autowired;
import org.springframework.beans.factory.annotation.Qualifier;
import org.springframework.stereotype.Service;

@Service
public class Reports {
    /** Two stores fit; the qualifier names one, against the preference. */
    @Autowired
    @Qualifier("slowStore")
    Store store;

    /** A class of the build no bean has. */
    @Inject
    Clock clock;

    /** Not a class of the build: the platform or the container provides it. */
    @Autowired
    Executor executor;
}
