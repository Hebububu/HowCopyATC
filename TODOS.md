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
- [x] 핵심 항목 뽑아 보여 주기 (`src/atc.rs`): 스쿼크, FL, 고도, heading, 속도, 활주로, 주파수, QNH/altimeter, ATIS 문자를 찾아 `>> SQK 2341 | FL300` 줄로 표시하고 로그에 저장
  - [x] 숫자 정규화: `squawk two three four one` → `2341`, `one two five decimal one five` → `125.15`, `flight level three zero zero` → `FL300`, `running 2-2 right` → `RWY 22R`
  - [x] 불가능한 값에 `(check)` 표시: 8·9가 들어간 스쿼크, 10 단위가 아닌 FL, 360 넘는 heading, 범위 밖 주파수·QNH
  - [ ] 유도로 경로 (`via Alpha, Bravo`): 공항 유도로 목록이 있어야 의미가 있어 3단계와 함께
- [ ] 힌트 효과 측정: 같은 녹음을 힌트 없이 / 공통 힌트 / 단계별 힌트로 `file` 명령에 돌려 **핵심 항목 정답률**을 비교 (전체 단어 정확도가 아니라)
- [ ] 힌트가 너무 길거나 엉뚱하면 오히려 없는 단어를 지어내는지 확인 (지난 시험에서 SID 이름을 넣었더니 경유지 이름을 지어냈음)
  - **확인됨 (JFK 녹음):** 힌트 `Kennedy Tower, runway 22R, 22L, line up and wait, cleared for takeoff, JetBlue, Delta, American`의 뒷부분이 여러 교신 끝에 그대로 붙어 나왔다. 힌트는 짧게, 실제 교신 문장처럼, 숫자 없이 쓰고, 결과 끝에 힌트 문구가 그대로 붙으면 잘라내는 처리가 필요하다
- [x] 잘못 들은 활주로를 공항 데이터로 잡기 (`src/airport.rs`, `data/airports.txt` OurAirports): 세션에서 가장 많이 들린 활주로 우선, 좌우만 모르면 `RWY 32 (check)`
- [x] 기본 힌트 자동 구성: `--airport` 관제소 이름 + 한국 항공사 + 표준 문구, 숫자 없이

## 모델 비교 결과 (2026-12-16, 김포 타워 VATSIM 녹음 67분, 교신 757건, RTX 5070)

정답 자막이 없어 공항 정보로 잰 지표. 자세한 표와 무작위 표본 40건은 `recordings/gimpo-tower/report.md` (로컬 전용).

| 모델 | 받아 적기 중앙값 (GPU) | 활주로 타당 | 콜사인+편명 | 핵심 항목 수 |
|---|---|---|---|---|
| small.en (기존) | 95ms (CPU 439ms) | 43% | 14 | 35 |
| **atc-large-v3 (jacktol)** | 365ms | 61% | 35 | **257** |
| **atc-turbo-us-v3 (thomaseibner)** | **63ms** | **65%** | 21 | 119 |
| atc-medium (jacktol) | 315ms | 36% | **44** | 249 |
| atc-turbo-atcosim | 64ms | 57% | 27 | 109 |
| large-v3-turbo (기본) | 71ms | 27% | 21 | 56 |

- [ ] 기본 모델 결정: 정확도 우선이면 atc-large-v3, 속도·VRAM 우선이면 atc-turbo-us-v3. MSFS를 켠 상태에서 VRAM과 지연 시간 재측정
- [ ] 표본 40건을 직접 듣고 모델별 핵심 항목 정답률 채점
- [ ] 활주로 오류 대부분이 "two" 오인식: `THREE TO RIGHT`, `running 3 try`, `THREE THREE`. 공항 활주로 목록에 맞추기(3단계)로 해결
- [ ] `(?)` 표시가 미세조정 모델에서 과하게 붙음: no_speech 확률이 믿을 만하지 않음. 반복·환각 문구일 때만 붙이도록 조정
- [ ] 한국어("감사합니다")가 섞인 교신 처리

## 콜사인 (2026-12-16)

숫자는 맞고 항공사 이름이 틀리는 경우가 대부분 → 숫자 우선으로 맞춘다 (`src/callsign.rs`). 김포 녹음, large 모델 기준:

| 단계 | 콜사인 잡은 교신 | 2번 이상 반복 비율 |
|---|---|---|
| 처음 (표 + 철자 비교) | 247/757 | 69% |
| 별칭·발음 비교·세션 기억 | 372 | 87% (단, 기억이 오답을 퍼뜨림: AUA 52, DLH 17) |
| 기억을 투표로, 발음 비교 엄격화, 관제 용어 제외 | 363 | 86% (AUA 0, DLH 2) |

- [x] 내 콜사인 강조 `--callsign`
- [x] ICAO 코드·호출명 표 + 별칭 + 발음 비교 + 한국 항공사 우선 + 세션 투표 기억
- [x] VATSIM 접속자 목록 `--airport` (보조: 매번 바뀌므로 기본은 표 기반)
- [x] `rescore` 명령 + `tools/callsign_stats.py`: Whisper 없이 규칙만 몇 초 만에 다시 평가
- [ ] 편명 자릿수 오류: SIA1190 / SIA190 / SIA1990. 비슷한 번호를 같은 콜사인으로 묶기
- [ ] 정답 콜사인 표 만들기 (김포 녹음 표본) 후 정확도를 숫자로
- [ ] 호출명 표 확장 (VATSIM에서 자주 보이는 가상 항공사 포함), 공항별로 있을 법한 항공사 가중치

## 음성 인식 정확도 (2026-12-16, 손으로 확인한 김포 64건)

평가: `recordings/gimpo-eval/label.html`(정답 입력) → `references.json` → `tools/score_eval.py` (핵심 항목·콜사인 재현율/정밀도, `--session`은 757건 전체 순서로 이력을 쌓은 뒤 채점)

| 설정 | 핵심 항목 R / P | 콜사인 R / P | 속도 |
|---|---|---|---|
| large 짧은 창, 힌트 없음 (이전 기본) | 60.5 / 72.2% | 34.4 / 52.4% | 333ms |
| **large 전체 창 + 힌트 (새 기본)** | 65.1 / 68.3% | **65.6 / 75.0%** | 490ms |
| turbo 최고 | 41.9 / 60.0% | 18.8 / 42.9% | 194ms |

- 실제 사용 조건(757건 전체 순서, `--airport RKSS,RKPC`, `--session` 채점): 이전 기본 핵심 항목 68.9 / 83.8%, 콜사인 53.1 / 63.0% → **새 기본 75.6 / 81.0%, 65.6 / 72.4%**, 받아 적기 중앙값 447ms. "THREE THREE" 활주로 오류는 모두 32R로 보정됨
- 남은 오류: 활주로를 아예 못 들음(3), 숫자 오인식(QNH 1003/1005, 스쿼크 4071/5071), 주파수 누락(2)
- 대역 필터, 음량 정규화, fallback은 효과 없음. 빔 탐색은 약간 좋아지지만 느림
- 짧은 창 + 힌트는 반복 오류가 크게 늘어남 → 힌트는 반드시 전체 창과 함께
- [ ] 정답 나머지 28건 (73~100번) 입력하면 표본 늘리기
- [ ] 다른 구조의 모델 비교: transcribe.cpp(MIT)로 Parakeet TDT, Canary, Cohere Transcribe 2, Qwen3-ASR (PuriPuly-heart 참고, AGPL이라 코드는 쓰지 않음)
- [ ] Silero VAD / Smart Turn으로 교신 경계 개선 (교신 중간에 끊기는 문제)
- [ ] 해독 단계 단어 우대(logits 필터): 힌트 없이 호출명·관제 문구 우대
- [ ] 직접 추가 학습: 김포 같은 한국 VATSIM 녹음 + 정답으로 large/turbo LoRA
- [ ] 채점 보완: `HP RWY 32R`과 정답의 `RWY 32R`처럼 같은 활주로가 다른 항목으로 잡힌 경우도 맞은 것으로

## 주파수가 어느 관제 기관인지 강조

`FREQ 119.75`만으로는 어디로 넘어가라는 건지 바로 알기 어렵다. 주파수 옆에 관제 기관을 붙여 강조한다.

```
>> FREQ 119.75 (Seoul Departure)   ← "contact departure 119.75"
>> FREQ 121.9 (Gimpo Ground)
```

- [ ] 공항 주파수 데이터 내장: OurAirports `airport-frequencies.csv`(퍼블릭 도메인)에서 `--airport` 공항의 ATIS / DEL / GND / TWR / APP / DEP 주파수와 이름을 가져온다
- [ ] 들은 주파수를 목록에 맞춰 기관 이름 표시. 목록에 없으면 `(check)`, 한 자리 틀린 주파수는 활주로처럼 가까운 실제 주파수로 보정 (예: "119.57" → 119.75)
- [ ] 교신 문장의 기관 이름("contact **departure**")과 주파수 목록의 기관이 다르면 `(check)`
- [ ] 색 구분: 다음에 바꿀 주파수(contact / monitor)는 더 눈에 띄게, ATIS 주파수 등 정보성 주파수는 덜 눈에 띄게
- [ ] VATSIM에서는 실제 접속 중인 관제사의 주파수가 데이터와 다를 수 있음: `--vatsim`일 때 VATSIM 데이터의 관제사 목록(콜사인·주파수)을 우선 사용
- [ ] 김포 정답 세트로 확인: "departure frequency 119.75" 등 주파수 누락 2건과 함께 채점

## 그 밖에

- [x] CUDA 빌드 (CUDA 13.5, RTX 5070): turbo 계열 받아 적기 약 65ms
- [x] ATC 전용 모델 7종 비교 (위 표). 가중치는 MIT/Apache, jacktol 모델의 학습 데이터 일부(UWB-ATCC)는 CC BY-NC-SA: 개인 용도로만, 모델 파일은 저장소에 넣지 않음. 변환: `tools/convert_models.py`
- [ ] 최근 교신 몇 개를 힌트로 넘기기: 10분 녹음을 한 번에 받아 적었을 때 콜사인이 훨씬 정확했음. 반복 오류가 늘어나는지 함께 확인
- [ ] 비교표(report.md) 생성 기능을 CLI에 넣기 (`report` 명령)
- [ ] GPUI 화면 (항상 위에 뜨는 작은 창, 확인 단축키)
