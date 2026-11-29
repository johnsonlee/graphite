package wiring.app;

public class Mailer {
    private final Audit audit;

    public Mailer(Audit audit) {
        this.audit = audit;
    }

    public void send(String to) {
        audit.record("mail:" + to);
    }
}
