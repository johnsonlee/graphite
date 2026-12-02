package wiring.app;

import jakarta.inject.Inject;
import jakarta.inject.Named;

/** JSR-330: named by its annotation, injected through a method, filled by a factory bean. */
@Named("notifier")
public class Notifier {
    private Mailer mailer;

    @Inject
    public void setMailer(Mailer mailer) {
        this.mailer = mailer;
    }

    public void notifyUser(String user) {
        mailer.send(user);
    }
}
