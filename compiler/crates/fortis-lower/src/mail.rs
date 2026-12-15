//! The mail kit's intrinsics in native code (`fortis.mail`; Platform 4.7; X-1419): fortis-native's `mail` (the HTTP
//! runtime's) checks, writes and submits; the kit's classes with fields are the program's structs, read and built here.
use fortis_mir::model::*;
use fortis_types::types::{strip, Type};
use crate::gen::{FnGen, Want};

/// Whether `name` is one of the kit's intrinsics.
pub fn handles(name: &str) -> bool {
    matches!(name, "Address.parse" | "Address.withName" | "SmtpLogin.of" | "Mailer.create" | "Mailer.withTimeout" | "Mailer.withMaxSize"
        | "Mailer.trusting" | "Mailer.send" | "Outbox.create" | "Outbox.mailer" | "Outbox.sent")
}

/// The type a call's result holds: `T` of `Outcome[T]` and of `List[T]`.
fn inner(ty: &Type) -> &Type {
    match strip(ty) {
        Type::Named(n) if matches!(n.name.as_str(), "Outcome" | "List") && n.args.len() == 1 => strip(&n.args[0]),
        t => t,
    }
}

/// The mailboxes of a list of the kit's `Address` values.
fn mailboxes(list: &str) -> String {
    format!("({list}).iter().map(|__a| rt::mail::mailbox(&__a.address, &__a.name)).collect()")
}

pub fn intrinsic(g: &mut FnGen, name: &str, args: &[Arg], ty: &Type, line: u32) -> String {
    let get = |g: &mut FnGen, i: usize| args.get(i).map(|a| g.expr(&a.value, Want::Any)).unwrap_or_else(|| "()".into());
    match name {
        "Address.parse" => {
            let text = get(g, 0);
            let made = crate::web::construct(g.prog, inner(ty), vec!["address: __address".into(), "name: None".into()]);
            format!("rt::mail::parse_address(rt::show::s(&{text})).map(|__address| {made})")
        }
        "Address.withName" => {
            let (address, name) = (get(g, 0), get(g, 1));
            crate::web::construct(g.prog, ty, vec![format!("address: ({address}).address.clone()"), format!("name: Some(rt::show::s(&{name}).to_string())")])
        }
        // the login's password is released for the kit's use by this call: the `secret.reveal` audit record, as
        // `reveal` writes it (Platform 8.1), once the three arguments are evaluated, in order, the access included
        // (D-2909)
        "SmtpLogin.of" => {
            let (user, password) = (get(g, 0), get(g, 1));
            let access = args.get(2).map(|a| g.expr(&a.value, Want::Value)).unwrap_or_else(|| "()".into());
            let at = format!("{:?}", format!("{}::{}", g.f.lexical_module(), g.f.label));
            let made = crate::web::construct(g.prog, ty, vec!["user: __user".into(), "password: __released".into()]);
            format!("{{ let __user = rt::show::s(&{user}).to_string(); let __password = &{password}; let _ = {access}; \
                     let __released = rt::mail::login_released(__password, {at}, {line}); {made} }}")
        }
        // the arguments in order, then the call (D-2909)
        "Mailer.create" => {
            let (network, clock, server) = (get(g, 0), get(g, 1), get(g, 2));
            format!("{{ let __n = &{network}; let __c = &{clock}; let __s = &{server}; rt::mail::Mailer::create(__n, __c, &__s.host, __s.port as i64, \
                     &rt::Show::show(&__s.security), __s.login.as_ref().map(|__l| (__l.user.clone(), __l.password.clone())), &__s.hello) }}")
        }
        "Mailer.withTimeout" => format!("{}.with_timeout({})", get(g, 0), args.get(1).map(|a| g.expr(&a.value, Want::Value)).unwrap_or_default()),
        "Mailer.withMaxSize" => format!("{}.with_max_size({} as i64)", get(g, 0), args.get(1).map(|a| g.expr(&a.value, Want::Value)).unwrap_or_default()),
        "Mailer.trusting" => format!("{}.trusting(rt::show::s(&{}))", get(g, 0), get(g, 1)),
        "Mailer.send" => {
            let (mailer, message) = (get(g, 0), get(g, 1));
            let draft = format!(
                "{{ let __m = &{message}; rt::mail::Draft {{ sender: rt::mail::mailbox(&__m.sender.address, &__m.sender.name), to: {}, cc: {}, bcc: {}, \
                 reply_to: __m.replyTo.as_ref().map(|__a| rt::mail::mailbox(&__a.address, &__a.name)), subject: __m.subject.clone(), text: __m.text.clone(), \
                 html: __m.html.as_ref().map(|__h| __h.content.clone()), \
                 attachments: __m.attachments.iter().map(|__f| rt::mail::File {{ name: __f.name.clone(), content_type: __f.contentType.clone(), content: __f.content.clone() }}).collect(), \
                 headers: __m.headers.iter().map(|__h| (__h.name.clone(), __h.value.clone())).collect() }} }}",
                mailboxes("__m.to"), mailboxes("__m.cc"), mailboxes("__m.bcc"));
            format!("{mailer}.send({draft})")
        }
        "Outbox.create" => "rt::mail::Outbox::create()".into(),
        "Outbox.mailer" => format!("{}.mailer(&{})", get(g, 0), get(g, 1)),
        "Outbox.sent" => {
            let made = crate::web::construct(g.prog, inner(ty), vec!["sender: __w.sender".into(), "recipients: __w.recipients".into(), "subject: __w.subject".into(),
                "text: __w.text".into(), "html: __w.html".into(), "attachments: __w.attachments".into(), "data: __w.data".into()]);
            format!("{}.sent().into_iter().map(|__w| {made}).collect::<Vec<_>>()", get(g, 0))
        }
        _ => g.err_pub(line, "unknown mail intrinsic"),
    }
}
