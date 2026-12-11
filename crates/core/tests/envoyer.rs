use briareus_core::envoyer::{Account, Deployment, Project, Server};
use briareus_core::json::Json;

fn json(text: &str) -> Json {
    Json::parse_str(text).expect("valid fixture")
}

#[test]
fn account_lists_and_save_results_keep_only_public_fields() {
    let value = json(r#"{"accounts":[{"id":1791403200000,"label":"Release","repo":"o/r","token":"private"},{}],"defaults":{"label":"","repo":""}}"#);
    let [account] = Account::parse_list(&value).try_into().unwrap_or_else(|_| panic!("one valid account"));
    assert_eq!(account, Account { id: 1791403200000, label: "Release".into(), repo: "o/r".into() });
    let saved = json(r#"{"account":{"id":1791403200000,"label":"Release","repo":"o/r"}}"#);
    assert_eq!(Account::parse(saved.get("account")), Some(account));
}

#[test]
fn project_list_and_detail_use_the_upstream_repo_and_branch() {
    let projects = Project::parse_list(&json(r#"{"projects":[{"id":3,"name":"Release","plain_repository":"o/r","branch":"main","token":"private"},{"id":1.5}]}"#));
    let [project] = projects.as_slice() else { panic!("one valid project") };
    assert_eq!(project, &Project { id: 3, name: "Release".into(), repository: "o/r".into(), branch: "main".into() });
    let detail = json(r#"{"project":{"id":3,"name":"Release","plain_repository":"o/r","branch":"main"}}"#);
    assert_eq!(Project::parse(detail.get("project")).as_ref(), Some(project));
}

#[test]
fn servers_use_envoyers_address_and_connection_state() {
    let values = Server::parse_list(&json(r#"{"servers":[{"id":1,"name":"web","ip_address":"web.example.com","connection_status":"connected"}]}"#));
    assert_eq!(values, [Server { name: "web".into(), host: "web.example.com".into(), status: "connected".into() }]);
}

#[test]
fn history_and_detail_parse_commit_fields_and_deployment_steps() {
    let values = Deployment::parse_list(&json(r#"{"deployments":[{"id":9,"status":"finished","commit_branch":"main","commit_hash":"abc","commit_author":"Author","commit_message":"Deploy fixture","created_at":"start","updated_at":"finish"}]}"#));
    let [row] = values.as_slice() else { panic!("one valid deployment") };
    assert_eq!(row.id, 9);
    assert_eq!(row.status, "finished");
    assert_eq!(row.branch, "main");
    assert_eq!(row.hash, "abc");
    assert_eq!(row.author, "Author");
    assert_eq!(row.message, "Deploy fixture");
    assert_eq!(row.created_at, "start");
    assert_eq!(row.updated_at, "finish");
    assert!(row.processes.is_empty());
    let detail = json(r#"{"deployment":{"id":9,"processes":[{"name":"Build","server_name":"web","status":"finished"}],"project":{"token":"private"}}}"#);
    let detail = Deployment::parse(detail.get("deployment")).unwrap();
    let [step] = detail.processes.as_slice() else { panic!("one process") };
    assert_eq!(step.name, "Build");
    assert_eq!(step.server, "web");
    assert_eq!(step.status, "finished");
}
