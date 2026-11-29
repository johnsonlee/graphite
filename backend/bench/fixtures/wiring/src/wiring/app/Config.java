package wiring.app;

import org.springframework.context.annotation.Bean;
import org.springframework.context.annotation.Configuration;

@Configuration
public class Config {
    /** A factory: the bean is the return type, with two names, and the parameter is injected. */
    @Bean(name = {"mailer", "aliasMailer"})
    public Mailer mailer(Audit audit) {
        return new Mailer(audit);
    }
}
