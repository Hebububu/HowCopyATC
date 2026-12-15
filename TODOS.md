# TODOS

## 주파수별 힌트 (최우선)

목표: 교신 전체를 완벽하게 받아 적는 것이 아니라, **복창해야 하는 핵심 항목을 틀리지 않는 것**. 나머지는 대충 맞아도 괜찮다.

지금은 `--prompt` 하나로 모든 주파수에 같은 힌트를 넣는다. 주파수(관제 단계)마다 나오는 핵심 항목이 다르니, 단계별 힌트 프로필로 나눈다.

### 단계별 핵심 항목

| 단계 | 반드시 잡아야 할 것 | 힌트로 넣을 단어 |
|---|---|---|
| **Delivery** | 목적지, SID/항로, 초기 고도(FL), 출발 주파수, **스쿼크** | `cleared to`, `via`, SID 이름(예: `BULTI1X`), 경유지, `climb via SID`, `flight level`, `squawk`, `departure frequency`, `information` + ATIS 문자 |
| **Ground** | 푸시백 방향, **유도로 경로**, 활주로, `hold short` 지점, 다음 주파수 | `pushback approved`, `face east/west`, `taxi to holding point`, `via`, 유도로 이름(Alpha, Bravo, …), `hold short`, `runway`, `contact Tower` |
| **Tower** | 활주로, `line up and wait`, 이·착륙 허가, 바람 | `line up and wait`, `cleared for takeoff`, `cleared to land`, `wind`, `runway`, `contact Departure` |
| **Departure / Approach** | 방향(heading), 고도, 속도, 직행 지점, 다음 주파수, QNH | `climb`, `descend`, `maintain`, `heading`, `speed`, `direct`, `QNH`, `contact`, 접근 절차 이름 |
| **Center** | 고도, 직행 지점, 다음 주파수 | `flight level`, `direct`, `contact`, 경유지 |

공통: 내 콜사인(예: `Air Busan 8011`)과 공항 이름은 모든 단계에 넣는다.

### 할 일

- [ ] 단계별 힌트 프로필 정의 (위 표를 데이터로: 기본 단어 목록 + 비행마다 바뀌는 값)
- [ ] 단계 선택 방법
  - [ ] 1차: CLI 플래그 `--phase delivery|ground|tower|departure|approach|center`
  - [ ] 2차: 실행 중 단축키로 단계 전환 (주파수 바꿀 때 같이 누르기)
  - [ ] 3차: 자동 판단. SimConnect로 COM1 활성 주파수를 읽고 공항 주파수 표와 맞춰 단계를 고른다
- [ ] 비행마다 바뀌는 값 넣기: SimBrief 계획에서 콜사인, 출발·도착 공항, SID/STAR, 경유지, 활주로를 가져와 힌트에 채운다
- [ ] 핵심 항목 뽑아 보여 주기: 받아 적은 글에서 스쿼크, FL/고도, heading, 주파수, 활주로, 유도로를 찾아 크게 따로 표시
  - 숫자 정규화: `squawk two three four one` → `2341`, `one two five decimal one five` → `125.15`, `flight level three zero zero` → `FL300`
- [ ] 힌트 효과 측정: 같은 녹음을 힌트 없이 / 공통 힌트 / 단계별 힌트로 `file` 명령에 돌려 **핵심 항목 정답률**을 비교 (전체 단어 정확도가 아니라)
- [ ] 힌트가 너무 길거나 엉뚱하면 오히려 없는 단어를 지어내는지 확인 (지난 시험에서 SID 이름을 넣었더니 경유지 이름을 지어냈음)

## 그 밖에

- [ ] CUDA 빌드 (RTX 5070: CUDA Toolkit 12.8 이상 필요) 후 지연 시간 재측정
- [ ] ATC 전용 Whisper 모델(jacktol/whisper-medium.en-fine-tuned-for-ATC)을 GGML로 변환해 비교. 라이선스 확인
- [ ] 최근 교신 몇 개를 힌트로 넘기기: 10분 녹음을 한 번에 받아 적었을 때 콜사인이 훨씬 정확했음. 반복 오류가 늘어나는지 함께 확인
- [ ] 비교표(report.md) 생성 기능을 CLI에 넣기 (`report` 명령)
- [ ] GPUI 화면 (항상 위에 뜨는 작은 창, 확인 단축키)
