#!/usr/bin/env python3
"""
CDK app for climb.pictorlabs.com.

    cdk synth  -c environment=dev
    cdk deploy -c environment=dev --all      (use app/scripts/deploy.sh)

Stacks per environment: ClimbDataStack-<env>, ClimbAuthStack-<env>,
ClimbWeatherStack-<env>, ClimbApiStack-<env>, ClimbWebStack-<env>. Settings live in environments.json
(climb_infra/config.py).
Optional: -c permissionsBoundaryArn=arn:aws:iam::...:policy/... applies an IAM
permissions boundary to every role the app creates.
"""

import aws_cdk as cdk
from aws_cdk import aws_iam as iam

from climb_infra.api_stack import ClimbApiStack
from climb_infra.auth_stack import ClimbAuthStack
from climb_infra.config import load_config
from climb_infra.data_stack import ClimbDataStack
from climb_infra.weather_stack import ClimbWeatherStack
from climb_infra.web_stack import ClimbWebStack

app = cdk.App()
env_name = app.node.try_get_context("environment") or "dev"
cfg = load_config(app, env_name)
env = cdk.Environment(account=cfg.account, region=cfg.region)

data = ClimbDataStack(app, f"ClimbDataStack-{env_name}", cfg=cfg, env=env)
auth = ClimbAuthStack(app, f"ClimbAuthStack-{env_name}", cfg=cfg, env=env)
weather = ClimbWeatherStack(app, f"ClimbWeatherStack-{env_name}", cfg=cfg, data=data, env=env)
api = ClimbApiStack(app, f"ClimbApiStack-{env_name}", cfg=cfg, data=data, auth=auth, weather=weather, env=env)
ClimbWebStack(app, f"ClimbWebStack-{env_name}", cfg=cfg, data=data, auth=auth, api=api, env=env)

cdk.Tags.of(app).add("app", "climb")
cdk.Tags.of(app).add("environment", env_name)
if cfg.permissions_boundary_arn:
    iam.PermissionsBoundary.of(app).apply(
        iam.ManagedPolicy.from_managed_policy_arn(app, "Boundary", cfg.permissions_boundary_arn))

app.synth()
