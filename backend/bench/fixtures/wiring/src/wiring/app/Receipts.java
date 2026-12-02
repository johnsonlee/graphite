package wiring.app;

import org.springframework.beans.factory.annotation.Autowired;
import org.springframework.beans.factory.annotation.Qualifier;
import org.springframework.stereotype.Service;

@Service
public class Receipts {
    /** Asked for by the second name of the factory's bean. */
    @Autowired
    @Qualifier("aliasMailer")
    Mailer mailer;

    public void send(String to) {
        mailer.send(to);
    }
}
