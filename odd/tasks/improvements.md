# Autonomous improvements after the unattended audit
feat/consolidate · autonomous per owner · cargo test --locked --workspace -- --test-threads=2 · no visual tests, fakes only
## Specs
S1 A slot that is missed, cancelled or rescheduled never renders its old job; manual renders still run.
S2 The media server caps concurrent connections and bounds the time to read a request head.
S3 A publish never starts for a slot that changed state meanwhile.
S4 The app can edit an account's note and colour.
S5 The app shows a campaign's occurrences with their reasons and can remove it, keeping or cancelling planned slots.
S6 The app shows an experiment's results per arm.
S7 An account with active campaigns is not deleted.
## Tasks
T1 S1 inline done
T2 S2 inline done
T3 S3 S7 inline done
T4 S4 worker done
T5 S5 worker done
T6 S6 worker done
T7 next audit round: cancel stops automatic posts, dead publishes finish experiments, damaged trash is listed, README — inline done
## Log
L1 "Segui con el proyecto no hagas tests visuales, se autonomo y automejora audita el estado actual, propone features, implementa repetidamente hasta que te frenes involuntariamente por limite externo. vos segui, no voy a poder contestarte te dejare solo trabajando, si algo depende de respuesta mia, determina que rompiste todo, por que nunca llegara la respuesta. Termina lo actual si hay algo antes de iniciar."
